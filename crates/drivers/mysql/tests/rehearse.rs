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

#[tokio::test]
#[ignore = "requires a disposable MySQL/MariaDB server and KLYNDB_TEST_MYSQL_URL"]
async fn cascade_warnings_follow_the_write_and_stop_at_cycles() {
    let url = std::env::var("KLYNDB_TEST_MYSQL_URL").unwrap();
    let db = Arc::new(Mysql::connect(&url, None, false, None).await.unwrap());
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let parent = format!("parent_{suffix}");
    let child = format!("child_{suffix}");
    let item = format!("item_{suffix}");
    run(&db, &format!("CREATE TABLE {parent}(id INT PRIMARY KEY, manager INT, FOREIGN KEY(manager) REFERENCES {parent}(id) ON DELETE CASCADE) ENGINE=InnoDB")).await;
    run(&db, &format!("CREATE TABLE {child}(id INT PRIMARY KEY, owner INT, FOREIGN KEY(owner) REFERENCES {parent}(id) ON DELETE CASCADE ON UPDATE SET NULL) ENGINE=InnoDB")).await;
    run(&db, &format!("CREATE TABLE {item}(id INT PRIMARY KEY, ref_id INT, FOREIGN KEY(ref_id) REFERENCES {child}(id) ON DELETE SET NULL) ENGINE=InnoDB")).await;
    run(&db, &format!("INSERT INTO {parent} VALUES (1,NULL),(2,1)")).await;
    run(&db, &format!("INSERT INTO {child} VALUES (3,1)")).await;
    run(&db, &format!("INSERT INTO {item} VALUES (4,3)")).await;

    for (kind, sql) in [
        (DmlKind::Delete, format!("DELETE FROM {parent} WHERE id=1")),
        (
            DmlKind::Update,
            format!("UPDATE {parent} SET manager=NULL WHERE id=1"),
        ),
    ] {
        let dml = Dml {
            sql,
            kind,
            schema: None,
            table: Some(parent.clone()),
            source: Some(parent.clone()),
            filter: Some("id=1".into()),
        };
        let diff = tokio::time::timeout(
            Duration::from_secs(5),
            db.rehearse(dml, None, CancellationToken::new()),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!diff.complete);
        let warnings = diff.warnings.join(" ");
        assert_eq!(warnings.matches(&child).count(), 1);
        assert_eq!(warnings.contains(&item), kind == DmlKind::Delete);
        assert_eq!(
            warnings.matches(&parent).count(),
            usize::from(kind == DmlKind::Delete)
        );
    }
    assert_eq!(run(&db, &format!("SELECT ref_id FROM {item}")).await, "3");
    for name in [item, child, parent] {
        run(&db, &format!("DROP TABLE {name}")).await;
    }
}
