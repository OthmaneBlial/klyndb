use klyndb_connections::{Connection, Store};
use klyndb_core::Engine;
use klyndb_mcp::{Server, serve};
use serde_json::{Value, json};
use std::path::Path;

fn save(state: &Path, name: &str, engine: &str, address: &str, read_only: bool) -> String {
    let mut config = Connection {
        id: String::new(),
        name: name.into(),
        engine: engine.into(),
        address: address.into(),
        environment: "production".into(),
        group: String::new(),
        color: String::new(),
        favorite: false,
        read_only,
        create_file: false,
    };
    let _ = config.validate();
    Store::open(state).unwrap().save(&config).unwrap();
    config.id
}
async fn call(server: &mut Server, name: &str, arguments: Value) -> (String, bool) {
    let reply = server
        .handle(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}))
        .await
        .unwrap();
    let result = &reply["result"];
    (
        result["content"][0]["text"].as_str().unwrap().into(),
        result["isError"].as_bool().unwrap(),
    )
}
/// Whatever an agent sends, the data stays as it was until a person commits.
async fn agent_cannot_commit(state: &Path, id: &str, name: &str, probe: impl AsyncFn() -> String) {
    let before = probe().await;
    let mut server = Server::open(state, vec![]).unwrap();
    let hello = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"editor"}}});
    let hello = server.handle(&hello).await.unwrap();
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
    let listed = server
        .handle(&json!({"jsonrpc":"2.0","id":0,"method":"tools/list"}))
        .await
        .unwrap();
    assert!(!listed.to_string().contains("\"name\":\"commit"));

    let on = |sql: &str| json!({"connection":name,"sql":sql});
    for sql in [
        "DELETE FROM shop_customers",
        "SELECT 1; DELETE FROM shop_customers",
        "BEGIN; DELETE FROM shop_customers; COMMIT",
        "DROP TABLE shop_customers",
        "EXPLAIN ANALYZE DELETE FROM shop_customers",
        "WITH d AS (DELETE FROM shop_customers RETURNING *) SELECT * FROM d",
    ] {
        assert!(call(&mut server, "query", on(sql)).await.1, "{sql}");
        assert_eq!(probe().await, before, "{sql}");
    }
    for sql in [
        "DELETE FROM shop_customers; COMMIT",
        "COMMIT",
        "DROP TABLE shop_customers",
        "DELETE FROM shop_customers WHERE id=1; -- \n COMMIT",
    ] {
        assert!(
            call(&mut server, "rehearse_write", on(sql)).await.1,
            "{sql}"
        );
        assert_eq!(probe().await, before, "{sql}");
    }
    let write = on("DELETE FROM shop_customers WHERE id=1");
    let (reply, failed) = call(&mut server, "rehearse_write", write).await;
    assert!(!failed, "{reply}");
    let reply: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["committed"], false);
    assert_eq!(reply["diff"]["rows_that_would_change"], 3);
    assert_eq!(probe().await, before, "a rehearsal is rolled back");
    for tool in ["commit_rehearsal", "commit", "discard_rehearsal"] {
        let ask = json!({"connection":name,"id":reply["rehearsal"]});
        assert!(call(&mut server, tool, ask).await.1);
    }
    assert_eq!(probe().await, before);
    let (rows, failed) = call(
        &mut server,
        "query",
        on("SELECT id,name FROM shop_customers ORDER BY id"),
    )
    .await;
    assert!(!failed && rows.contains("Ada"), "{rows}");

    // The person's app, a different process in reality, sees and commits it.
    let app = Engine::new(Store::open(state).unwrap());
    let pending = app.pending_rehearsals().unwrap();
    assert_eq!((pending.len(), pending[0].origin.as_str()), (1, "an agent"));
    app.connect(id, None, None, None).await.unwrap();
    app.commit_rehearsal(&pending[0].id, 30).await.unwrap();
    assert_ne!(probe().await, before);
    app.disconnect(id).await.unwrap();
}
#[tokio::test]
async fn sqlite_agent_cannot_commit() {
    let dir = tempfile::tempdir().unwrap();
    let (path, state) = (dir.path().join("shop.db"), dir.path().join("state.sqlite"));
    let open = || rusqlite::Connection::open(&path).unwrap();
    open().execute_batch("CREATE TABLE shop_customers(id INTEGER PRIMARY KEY,name TEXT); CREATE TABLE shop_orders(id INTEGER PRIMARY KEY,customer INTEGER REFERENCES shop_customers ON DELETE CASCADE); INSERT INTO shop_customers VALUES(1,'Ada'),(2,'Lin'); INSERT INTO shop_orders VALUES(1,1),(2,1),(3,2)").unwrap();
    let id = save(&state, "Shop", "sqlite", &path.to_string_lossy(), false);
    agent_cannot_commit(&state, &id, "Shop", async || {
        open()
            .query_row("SELECT (SELECT group_concat(name) FROM shop_customers)||(SELECT count(*) FROM shop_orders)", [], |r| r.get(0))
            .unwrap()
    })
    .await;
}
#[tokio::test]
#[ignore = "requires a disposable PostgreSQL server and KLYNDB_TEST_POSTGRES_URL"]
async fn postgres_agent_cannot_commit() {
    let url = std::env::var("KLYNDB_TEST_POSTGRES_URL").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state.sqlite");
    let admin = Engine::new(Store::open(&dir.path().join("admin.sqlite")).unwrap());
    let probe_id = save(
        &dir.path().join("admin.sqlite"),
        "Admin",
        "postgres",
        &url,
        false,
    );
    admin.connect(&probe_id, None, None, None).await.unwrap();
    let run = async |sql: &str| {
        let job = admin
            .start(probe_id.clone(), sql.into(), 10, 30, true)
            .await
            .unwrap();
        let job = admin.job(&job).unwrap();
        while !job.status().unwrap().done {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let status = job.status().unwrap();
        assert!(status.error.is_none(), "{:?}", status.error);
        format!("{:?}", job.page(0, 0, 10).unwrap_or_default())
    };
    run("DROP TABLE IF EXISTS shop_orders, shop_customers; CREATE TABLE shop_customers(id int PRIMARY KEY,name text); CREATE TABLE shop_orders(id int PRIMARY KEY,customer int REFERENCES shop_customers ON DELETE CASCADE); INSERT INTO shop_customers VALUES(1,'Ada'),(2,'Lin'); INSERT INTO shop_orders VALUES(1,1),(2,1),(3,2)").await;
    let id = save(&state, "Shop", "postgres", &url, false);
    agent_cannot_commit(&state, &id, "Shop", async || {
        run("SELECT (SELECT string_agg(name,',' ORDER BY id) FROM shop_customers)||(SELECT count(*) FROM shop_orders)").await
    })
    .await;
    run("DROP TABLE shop_orders, shop_customers").await;
}
#[tokio::test]
async fn never_reveals_addresses_or_connections_outside_the_allowlist() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state.sqlite");
    let secret = "postgresql://internal_user@secret-host.example/billing";
    save(&state, "Billing", "postgres", secret, true);
    save(&state, "Private", "sqlite", "/private/place.db", false);
    let server = Server::open(&state, vec!["Billing".into()]).unwrap();
    let requests = [
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string(),
        "not json".into(),
        json!({"jsonrpc":"2.0","id":"a","method":"tools/call","params":{"name":"list_connections"}}).to_string(),
        json!({"jsonrpc":"2.0","id":"b","method":"tools/call","params":{"name":"list_tables","arguments":{"connection":"Private"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":"c","method":"nope"}).to_string(),
    ]
    .join("\n");
    let mut output = vec![];
    serve(server, requests.as_bytes(), &mut output)
        .await
        .unwrap();
    let output = String::from_utf8(output).unwrap();
    let lines: Vec<Value> = output
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4, "notifications get no answer");
    assert_eq!(lines[0]["error"]["code"], -32700);
    assert!(lines[1].to_string().contains("Billing"));
    for hidden in ["Private", "secret-host", "internal_user", "place.db"] {
        assert!(!output.contains(hidden), "{hidden}");
    }
    assert!(lines[2].to_string().contains("Unknown connection"));
    assert_eq!(lines[3]["error"]["code"], -32601);
    assert!(Server::open(&state, vec!["Missing".into()]).is_err());
}
