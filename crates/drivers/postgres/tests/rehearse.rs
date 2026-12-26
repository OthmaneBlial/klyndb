use klyndb_driver_api::{
    Batch, Error, Session,
    rehearse::{Dml, DmlKind, Rehearsal},
};
use klyndb_postgres::Postgres;
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn dml(sql: &str) -> Dml {
    Dml {
        sql: sql.into(),
        kind: DmlKind::Other,
        schema: None,
        table: None,
        source: None,
        filter: None,
    }
}
async fn run(db: &Arc<Postgres>, sql: &str) -> String {
    let (tx, mut rx) = mpsc::channel(8);
    let (session, sql) = (db.clone(), sql.to_owned());
    let task = tokio::spawn(async move {
        session
            .execute(sql, tx, CancellationToken::new(), 100)
            .await
    });
    let mut text = vec![];
    while let Some(batch) = rx.recv().await {
        if let Batch::Rows(rows) = batch {
            text.extend(rows.iter().flatten().map(|c| c.text()));
        }
    }
    task.await.unwrap().unwrap();
    text.join("|")
}
async fn rehearse(db: &Arc<Postgres>, sql: &str) -> Result<Rehearsal, Error> {
    db.rehearse(dml(sql), None, CancellationToken::new()).await
}
fn shape(r: &Rehearsal) -> Vec<(String, usize, usize, usize)> {
    let mut tables: Vec<_> = r
        .tables
        .iter()
        .map(|t| {
            let count = |b, a| {
                t.rows
                    .iter()
                    .filter(|r| (r.before.is_some(), r.after.is_some()) == (b, a))
                    .count()
            };
            (
                t.name.clone(),
                count(false, true),
                count(true, true),
                count(true, false),
            )
        })
        .collect();
    tables.sort();
    tables
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL server and KLYNDB_TEST_POSTGRES_URL"]
async fn cascades_triggers_cancellation_and_drift() {
    let url = std::env::var("KLYNDB_TEST_POSTGRES_URL").unwrap();
    let db = Arc::new(Postgres::connect(&url, None, false, None).await.unwrap());
    let other = Arc::new(Postgres::connect(&url, None, false, None).await.unwrap());
    let s = format!("rehearse_{}", uuid::Uuid::new_v4().simple());
    run(&db, &format!("CREATE SCHEMA {s}; SET search_path={s}")).await;
    run(&other, &format!("SET search_path={s}")).await;
    run(&db, "
        CREATE TABLE customers(id int PRIMARY KEY, name text, orders int DEFAULT 0);
        CREATE TABLE orders(id int PRIMARY KEY, customer_id int REFERENCES customers ON DELETE CASCADE, note text);
        CREATE TABLE audit(id bigserial PRIMARY KEY, event text, at timestamptz DEFAULT now());
        CREATE TABLE late(event text);
        CREATE FUNCTION gone() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
            BEGIN INSERT INTO audit(event) VALUES('deleted '||old.name); EXCEPTION WHEN unique_violation THEN NULL; END;
            BEGIN INSERT INTO audit(event) VALUES('undone'); RAISE unique_violation; EXCEPTION WHEN unique_violation THEN NULL; END;
            RETURN old; END $$;
        CREATE TRIGGER gone AFTER DELETE ON customers FOR EACH ROW EXECUTE FUNCTION gone();
        CREATE FUNCTION later() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO late VALUES('deferred'); RETURN NULL; END $$;
        CREATE CONSTRAINT TRIGGER later AFTER DELETE ON orders DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION later();
        INSERT INTO customers VALUES(1,'Ada'),(2,'Lin'),(3,'Sam');
        INSERT INTO orders VALUES(1,1,'a'),(2,1,'b'),(3,2,'c');").await;
    let dump = "SELECT (SELECT string_agg(c::text,',' ORDER BY id) FROM customers c)||(SELECT string_agg(o::text,',' ORDER BY id) FROM orders o)||(SELECT count(*) FROM audit)||(SELECT count(*) FROM late)";
    let before = run(&db, dump).await;

    let delete = "DELETE FROM customers WHERE id=1";
    let diff = rehearse(&db, delete).await.unwrap();
    assert!(diff.complete);
    assert_eq!(diff.reported, 1);
    let expected = [
        ("audit", 1, 0, 0),
        ("customers", 0, 0, 1),
        ("late", 2, 0, 0),
        ("orders", 0, 0, 2),
    ];
    assert_eq!(
        shape(&diff),
        expected.map(|(n, i, u, d)| (n.to_string(), i, u, d))
    );
    let audit = diff.tables.iter().find(|t| t.name == "audit").unwrap();
    assert_eq!(
        audit.volatile,
        [0, 2],
        "sequence and clock values are not promised"
    );
    let orders = diff.tables.iter().find(|t| t.name == "orders").unwrap();
    assert!(
        orders
            .rows
            .iter()
            .any(|r| r.before.as_ref().unwrap()[2].text() == "b")
    );
    assert_eq!(run(&db, dump).await, before, "a rehearsal changes nothing");

    // The foreign key check only locks the customer; it must not appear as changed.
    let insert = rehearse(&db, "INSERT INTO orders VALUES(9,3,'new') RETURNING id")
        .await
        .unwrap();
    assert_eq!(shape(&insert), [("orders".to_string(), 1, 0, 0)]);
    let update = rehearse(
        &db,
        "WITH u AS (UPDATE orders SET note='z' WHERE id<3 RETURNING *) SELECT count(*) FROM u",
    )
    .await
    .unwrap();
    assert_eq!(shape(&update), [("orders".to_string(), 0, 2, 0)]);

    // Drift: another session edits a row that the approved cascade would delete.
    run(
        &other,
        "UPDATE orders SET note='edited elsewhere' WHERE id=2",
    )
    .await;
    let edited = run(&db, dump).await;
    let stale = db
        .rehearse(dml(delete), Some(Arc::new(diff)), CancellationToken::new())
        .await;
    assert!(stale.unwrap_err().message.contains("rows in orders differ"));
    assert_eq!(
        run(&db, dump).await,
        edited,
        "a drifted commit changes nothing"
    );

    // Cancel while the write is running.
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        stop.cancel();
    });
    let slow = db
        .rehearse(
            dml("DELETE FROM customers WHERE pg_sleep(5) IS NOT NULL"),
            None,
            cancel,
        )
        .await;
    assert!(slow.unwrap_err().message.contains("cancelled"));
    assert_eq!(
        run(&db, dump).await,
        edited,
        "a cancelled rehearsal changes nothing"
    );

    // A blocked write gives up instead of queueing behind another session forever.
    run(&other, "BEGIN; UPDATE customers SET name='held' WHERE id=1").await;
    let began = std::time::Instant::now();
    assert!(
        rehearse(&db, delete)
            .await
            .unwrap_err()
            .message
            .contains("55P03")
    );
    assert!(began.elapsed() < Duration::from_secs(9));
    let open = rehearse(&other, delete).await.unwrap_err();
    assert!(open.message.contains("open transaction"));
    run(&other, "ROLLBACK").await;

    let fresh = rehearse(&db, delete).await.unwrap();
    db.rehearse(dml(delete), Some(Arc::new(fresh)), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(run(&other, "SELECT (SELECT count(*) FROM customers),(SELECT count(*) FROM orders),(SELECT string_agg(event,',') FROM audit),(SELECT count(*) FROM late)").await, "2|1|deleted Ada|2");
    let reader = Postgres::connect(&url, None, true, None).await.unwrap();
    assert!(
        reader
            .rehearse(dml(delete), None, CancellationToken::new())
            .await
            .is_err()
    );
    run(&db, &format!("DROP SCHEMA {s} CASCADE")).await;
}
