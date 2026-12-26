use klyndb_connections::{Connection, Store};
use klyndb_core::Engine;

fn count(path: &std::path::Path) -> i64 {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
        .unwrap()
}
#[tokio::test]
async fn one_approval_commits_once_and_read_only_never_rehearses() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY); INSERT INTO t VALUES(1),(2),(3)")
        .unwrap();
    let store = || Store::open(&dir.path().join("state.sqlite")).unwrap();
    let engine = Engine::new(store());
    let mut config = Connection {
        id: String::new(),
        name: "Rehearse".into(),
        engine: "sqlite".into(),
        address: path.to_string_lossy().into(),
        environment: "production".into(),
        group: String::new(),
        color: String::new(),
        favorite: false,
        read_only: false,
        create_file: false,
    };
    config.validate().unwrap();
    engine.store.save(&config).unwrap();
    let id = config.id.clone();
    let delete = "DELETE FROM t WHERE id=1";
    engine.connect(&id, None, None, None).await.unwrap();
    let first = engine.rehearse(&id, delete, "editor", 10).await.unwrap();
    assert_eq!((first.result.reported, count(&path)), (1, 3));
    assert!(engine.pending_rehearsals().unwrap().is_empty());
    for sql in ["DROP TABLE t", "DELETE FROM t; DELETE FROM t", "SELECT 1"] {
        assert!(engine.rehearse(&id, sql, "editor", 10).await.is_err());
    }
    engine.commit_rehearsal(&first.id, 10).await.unwrap();
    assert_eq!(count(&path), 2);
    let again = engine.commit_rehearsal(&first.id, 10).await;
    assert!(again.is_err(), "an approval is spent by its commit");

    // An agent's process leaves its rehearsal for the app to review.
    let agent = Engine::new(store());
    agent.connect(&id, None, None, None).await.unwrap();
    let asked = agent
        .rehearse(&id, "DELETE FROM t WHERE id=2", "Agent", 10)
        .await
        .unwrap();
    assert_eq!(engine.pending_rehearsals().unwrap()[0].id, asked.id);
    engine.discard_rehearsal(&asked.id).unwrap();
    assert!(engine.commit_rehearsal(&asked.id, 10).await.is_err());
    assert!(engine.pending_rehearsals().unwrap().is_empty());
    assert_eq!(count(&path), 2);

    let reader = Engine::new(store()).read_only();
    reader.connect(&id, None, None, None).await.unwrap();
    assert!(reader.rehearse(&id, delete, "editor", 10).await.is_err());
}
#[tokio::test]
async fn sample_shop_makes_a_telling_first_rehearsal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.db");
    klyndb_core::rehearsal::create_sample(&path).unwrap();
    klyndb_core::rehearsal::create_sample(&path).unwrap();
    let engine = Engine::new(Store::open(&dir.path().join("state.sqlite")).unwrap());
    let id = uuid::Uuid::new_v4().to_string();
    let config = serde_json::json!({"id":id,"name":"Sample","engine":"sqlite","address":path,"environment":"development","group":"","color":"","favorite":false,"read_only":false,"create_file":false});
    engine
        .store
        .save(&serde_json::from_value(config).unwrap())
        .unwrap();
    engine.connect(&id, None, None, None).await.unwrap();
    let diff = engine
        .rehearse(&id, "DELETE FROM customers WHERE id = 3", "editor", 10)
        .await
        .unwrap()
        .result;
    let rows: usize = diff.tables.iter().map(|t| t.rows.len()).sum();
    assert_eq!((diff.reported, rows, diff.tables.len()), (1, 10, 5));
}
