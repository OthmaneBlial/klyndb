use klyndb_driver_api::{
    Batch, Session,
    rehearse::{Dml, DmlKind},
};
use klyndb_mssql::SqlServer;
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

async fn run(db: &Arc<SqlServer>, sql: &str) -> String {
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
#[ignore = "requires a disposable SQL Server, KLYNDB_TEST_MSSQL_URL and KLYNDB_TEST_MSSQL_PASSWORD"]
async fn target_diff_cancellation_and_drift() {
    let url = std::env::var("KLYNDB_TEST_MSSQL_URL").unwrap();
    let password = std::env::var("KLYNDB_TEST_MSSQL_PASSWORD").unwrap();
    let db = Arc::new(
        SqlServer::connect(&url, Some(&password), false)
            .await
            .unwrap(),
    );
    let name = format!("rehearse_{}", uuid::Uuid::new_v4().simple());
    run(
        &db,
        &format!("CREATE TABLE {name}(id nvarchar(20) PRIMARY KEY, n int, seq int IDENTITY)"),
    )
    .await;
    run(
        &db,
        &format!("INSERT INTO {name}(id,n) VALUES(N'it''s',1),(N'b',2),(N'c',3)"),
    )
    .await;
    let dump = format!("SELECT id,n FROM {name} ORDER BY n,id");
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
    assert_eq!(
        (diff.reported, diff.complete, diff.tables[0].rows.len()),
        (2, false, 2)
    );
    assert_eq!(run(&db, &dump).await, before);
    let insert = dml(
        format!("INSERT INTO {name}(id,n) VALUES(N'new',9)"),
        DmlKind::Insert,
        None,
    );
    let added = db
        .rehearse(insert, None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(added.tables[0].volatile, [2], "IDENTITY is not promised");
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

    // Another session holds a row: cancel while the write waits for its lock.
    let other = Arc::new(
        SqlServer::connect(&url, Some(&password), false)
            .await
            .unwrap(),
    );
    run(
        &other,
        &format!("BEGIN TRANSACTION; UPDATE {name} SET n=n WHERE id=N'b'"),
    )
    .await;
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        stop.cancel();
    });
    let blocked = db.rehearse(update.clone(), None, cancel).await;
    assert!(blocked.unwrap_err().message.contains("cancelled"));
    run(&other, "ROLLBACK TRANSACTION").await;
    assert_eq!(run(&db, &dump).await, edited);

    let fresh = Arc::new(
        db.rehearse(update.clone(), None, CancellationToken::new())
            .await
            .unwrap(),
    );
    db.rehearse(update, Some(fresh), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(run(&db, &format!("SELECT SUM(n) FROM {name}")).await, "25");
    run(&db, &format!("DROP TABLE {name}")).await;
}
