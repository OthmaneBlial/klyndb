use klyndb_driver_api::{
    Batch, Session,
    rehearse::{Dml, DmlKind},
};
use klyndb_mysql::Mysql;
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

async fn run(db: &Arc<Mysql>, sql: &str) -> String {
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

#[tokio::test]
#[ignore = "requires a disposable MySQL/MariaDB server and KLYNDB_TEST_MYSQL_URL"]
async fn target_diff_cancellation_and_drift() {
    let url = std::env::var("KLYNDB_TEST_MYSQL_URL").unwrap();
    let db = Arc::new(Mysql::connect(&url, None, false, None).await.unwrap());
    let name = format!("rehearse_{}", uuid::Uuid::new_v4().simple());
    run(&db, &format!("CREATE TABLE {name}(id varchar(20) COLLATE utf8mb4_bin PRIMARY KEY, n int, at timestamp NOT NULL DEFAULT '2020-01-01 00:00:00' ON UPDATE CURRENT_TIMESTAMP) ENGINE=InnoDB")).await;
    run(
        &db,
        &format!("INSERT INTO {name}(id,n) VALUES('it''s',1),('b\\\\',2),('c',3)"),
    )
    .await;
    let dump = format!("SELECT group_concat(id,n ORDER BY n) FROM {name}");
    let before = run(&db, &dump).await;
    let dml = |sql: String, kind, filter: Option<&str>| Dml {
        sql,
        kind,
        schema: None,
        table: Some(name.clone()),
        source: Some(name.clone()),
        filter: filter.map(Into::into),
    };
    let update = dml(
        format!("UPDATE {name} SET n=n+10 WHERE n<3"),
        DmlKind::Update,
        Some("n<3"),
    );
    let diff = db
        .rehearse(update.clone(), None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!((diff.reported, diff.complete), (2, false));
    assert_eq!(diff.tables[0].rows.len(), 2);
    assert_eq!(diff.tables[0].volatile, [2]);
    assert_eq!(run(&db, &dump).await, before);
    let insert = dml(
        format!("INSERT INTO {name}(id,n) VALUES('new',9)"),
        DmlKind::Insert,
        None,
    );
    let added = db
        .rehearse(insert, None, CancellationToken::new())
        .await
        .unwrap();
    assert!(added.tables[0].rows.len() == 1 && added.tables[0].rows[0].before.is_none());
    let moved = dml(
        format!("UPDATE {name} SET id='moved' WHERE n=3"),
        DmlKind::Update,
        Some("n=3"),
    );
    let moved = db.rehearse(moved, None, CancellationToken::new()).await;
    assert!(moved.unwrap_err().message.contains("primary keys"));
    assert_eq!(run(&db, &dump).await, before);

    run(&db, &format!("UPDATE {name} SET n=0 WHERE n=1")).await;
    let edited = run(&db, &dump).await;
    let stale = db
        .rehearse(
            update.clone(),
            Some(Arc::new(diff)),
            CancellationToken::new(),
        )
        .await;
    assert!(stale.unwrap_err().message.contains("Not committed"));
    assert_eq!(run(&db, &dump).await, edited);

    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        stop.cancel();
    });
    let slow = dml(
        format!("DELETE FROM {name} WHERE sleep(3)=0"),
        DmlKind::Delete,
        Some("sleep(3)=0"),
    );
    let began = std::time::Instant::now();
    let slow = db.rehearse(slow, None, cancel).await;
    assert!(slow.unwrap_err().message.contains("cancelled"));
    assert!(began.elapsed() < Duration::from_secs(3));
    assert_eq!(run(&db, &dump).await, edited);

    let fresh = Arc::new(
        db.rehearse(update.clone(), None, CancellationToken::new())
            .await
            .unwrap(),
    );
    db.rehearse(update, Some(fresh), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(run(&db, &format!("SELECT sum(n) FROM {name}")).await, "25");
    run(&db, &format!("DROP TABLE {name}")).await;
}
