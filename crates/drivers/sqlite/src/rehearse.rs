use super::{cell, err, query_error};
use klyndb_driver_api::{
    rehearse::{Budget, Dml, Rehearsal, RowChange, TableDiff},
    *,
};
use rusqlite::{
    Connection, ffi,
    hooks::{Action, PreUpdateCase, PreUpdateNewValueAccessor, PreUpdateOldValueAccessor},
    types::ValueRef,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

struct Event {
    schema: String,
    table: String,
    old: Option<(i64, Row)>,
    new: Option<(i64, Row)>,
}
#[derive(Default)]
struct Recorder {
    events: Vec<Event>,
    budget: Budget,
    failure: Option<Error>,
}
/// Virtual generated columns are not stored; SQLite reports them as out of range
/// and `net_changes` leaves them out of the diff.
fn stored(value: rusqlite::Result<ValueRef<'_>>) -> Result<Cell> {
    match value {
        Ok(value) => Ok(cell(value)),
        Err(rusqlite::Error::SqliteFailure(e, _)) if e.extended_code == ffi::SQLITE_RANGE => {
            Ok(Cell::Null)
        }
        Err(e) => Err(err(e)),
    }
}
fn old_row(access: &PreUpdateOldValueAccessor) -> Result<(i64, Row)> {
    let row = (0..access.get_column_count())
        .map(|i| stored(access.get_old_column_value(i)))
        .collect::<Result<_>>()?;
    Ok((access.get_old_row_id(), row))
}
fn new_row(access: &PreUpdateNewValueAccessor) -> Result<(i64, Row)> {
    let row = (0..access.get_column_count())
        .map(|i| stored(access.get_new_column_value(i)))
        .collect::<Result<_>>()?;
    Ok((access.get_new_row_id(), row))
}
impl Recorder {
    fn record(&mut self, schema: &str, table: &str, case: &PreUpdateCase) -> Result<()> {
        let (old, new) = match case {
            PreUpdateCase::Insert(new) => (None, Some(new_row(new)?)),
            PreUpdateCase::Delete(old) => (Some(old_row(old)?), None),
            PreUpdateCase::Update {
                old_value_accessor,
                new_value_accessor,
            } => (
                Some(old_row(old_value_accessor)?),
                Some(new_row(new_value_accessor)?),
            ),
            PreUpdateCase::Unknown => {
                return Err(Error::new("SQLite reported an unknown row change"));
            }
        };
        for (_, row) in old.iter().chain(&new) {
            self.budget.add(row)?;
        }
        self.events.push(Event {
            schema: schema.into(),
            table: table.into(),
            old,
            new,
        });
        Ok(())
    }
}
/// Fold the event log into one net change per row, across every touched table.
fn net_changes(conn: &Connection, events: Vec<Event>) -> Result<Vec<TableDiff>> {
    let mut tables: Vec<((String, String), Vec<Event>)> = vec![];
    for event in events {
        let name = (event.schema.clone(), event.table.clone());
        match tables.iter_mut().find(|(n, _)| *n == name) {
            Some((_, events)) => events.push(event),
            None => tables.push((name, vec![event])),
        }
    }
    let mut result = vec![];
    for ((schema, name), events) in tables {
        let without_rowid: bool = conn
            .query_row(
                "SELECT wr FROM pragma_table_list WHERE schema=? AND name=?",
                [&schema, &name],
                |r| r.get(0),
            )
            .map_err(err)?;
        let columns = conn
            .prepare("SELECT cid,name,pk FROM pragma_table_xinfo(?,?) WHERE hidden IN (0,3) ORDER BY cid")
            .and_then(|mut s| {
                s.query_map([&name, &schema], |r| {
                    Ok((r.get::<_, u32>(0)? as usize, r.get::<_, String>(1)?, r.get::<_, i64>(2)? > 0))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(err)?;
        let key: Vec<_> = (0..columns.len()).filter(|&i| columns[i].2).collect();
        let visible = |row: Row| -> Row {
            columns
                .iter()
                .map(|(cid, _, _)| row.get(*cid).cloned().unwrap_or(Cell::Null))
                .collect()
        };
        let identity = |rowid: i64, row: &Row| -> Vec<String> {
            if without_rowid {
                key.iter().map(|&i| row[i].text()).collect()
            } else {
                vec![rowid.to_string()]
            }
        };
        let mut rows: Vec<RowChange> = vec![];
        let mut index = HashMap::new();
        for event in events {
            let old = event.old.map(|(id, row)| {
                let row = visible(row);
                (identity(id, &row), row)
            });
            let new = event.new.map(|(id, row)| {
                let row = visible(row);
                (identity(id, &row), row)
            });
            let known = match (&old, &new) {
                (Some((id, _)), _) | (None, Some((id, _))) => index.get(id).copied(),
                _ => None,
            };
            let entry = known.unwrap_or_else(|| {
                rows.push(RowChange {
                    before: old.as_ref().map(|(_, row)| row.clone()),
                    after: None,
                });
                rows.len() - 1
            });
            if let (Some((from, _)), Some((to, _))) = (&old, &new)
                && from != to
            {
                index.remove(from);
            }
            if let Some((id, _)) = new.as_ref().or(old.as_ref()) {
                index.insert(id.clone(), entry);
            }
            rows[entry].after = new.map(|(_, row)| row);
        }
        rows.retain(|r| r.before != r.after);
        if !rows.is_empty() {
            result.push(TableDiff {
                schema,
                name,
                columns: columns.into_iter().map(|(_, name, _)| name).collect(),
                key,
                volatile: vec![],
                rows,
            });
        }
    }
    Ok(result)
}
/// Execute inside a new transaction, which stays open when this succeeds.
fn attempt(conn: &mut Connection, dml: &Dml) -> Result<Rehearsal> {
    conn.execute_batch("BEGIN IMMEDIATE").map_err(err)?;
    let recorder = Arc::new(Mutex::new(Recorder::default()));
    let sink = recorder.clone();
    conn.preupdate_hook(Some(
        move |_: Action, schema: &str, table: &str, case: &PreUpdateCase| {
            if table.starts_with("sqlite_") {
                return;
            }
            let mut recorder = sink.lock().unwrap_or_else(|e| e.into_inner());
            if recorder.failure.is_none()
                && let Err(error) = recorder.record(schema, table, case)
            {
                recorder.failure = Some(error);
            }
        },
    ))
    .map_err(err)?;
    let written = (|| {
        let mut statement = conn
            .prepare(&dml.sql)
            .map_err(|e| query_error(e, &dml.sql))?;
        let mut rows = statement.query([]).map_err(err)?;
        while rows.next().map_err(err)?.is_some() {}
        Ok(conn.changes())
    })();
    conn.preupdate_hook(None::<fn(Action, &str, &str, &PreUpdateCase)>)
        .map_err(err)?;
    let reported = written?;
    let recorder = std::mem::take(&mut *recorder.lock().map_err(err)?);
    if let Some(error) = recorder.failure {
        return Err(error);
    }
    Ok(Rehearsal {
        reported,
        complete: true,
        warnings: vec![],
        tables: net_changes(conn, recorder.events)?,
    })
}
pub(super) fn rehearse(
    conn: &mut Connection,
    dml: &Dml,
    approved: Option<&Rehearsal>,
    cancel: CancellationToken,
) -> Result<Rehearsal> {
    if !conn.is_autocommit() {
        return Err(Error::new(
            "Commit or roll back the open transaction before rehearsing",
        ));
    }
    let token = cancel.clone();
    conn.progress_handler(1000, Some(move || token.is_cancelled()))
        .map_err(err)?;
    let check = || {
        if cancel.is_cancelled() {
            Err(Error::new("Rehearsal cancelled. Nothing was changed."))
        } else {
            Ok(())
        }
    };
    let result = (|| {
        check()?;
        let mut first = attempt(conn, dml)?;
        if let Some(approved) = approved {
            if let Some(reason) = approved.drift(&first) {
                return Err(Error::new(format!(
                    "Not committed: {reason}. Nothing was changed. Rehearse again to review the new result."
                )));
            }
            check()?;
            conn.progress_handler(0, None::<fn() -> bool>)
                .map_err(err)?;
            conn.execute_batch("COMMIT").map_err(err)?;
            return Ok(first);
        }
        conn.execute_batch("ROLLBACK").map_err(err)?;
        if first.writes_values() {
            if first.contains_clock() {
                // SQLite clocks have one-second resolution by default.
                std::thread::sleep(Duration::from_millis(1100));
            }
            check()?;
            first.mark_volatile(&attempt(conn, dml)?)?;
        }
        Ok(first)
    })();
    conn.progress_handler(0, None::<fn() -> bool>)
        .map_err(err)?;
    if !conn.is_autocommit() {
        conn.execute_batch("ROLLBACK").map_err(err)?;
    }
    if cancel.is_cancelled() && result.is_err() {
        check()?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sqlite;
    fn dml(sql: &str) -> Dml {
        Dml {
            sql: sql.into(),
            kind: klyndb_driver_api::rehearse::DmlKind::Other,
            schema: None,
            table: None,
            source: None,
            filter: None,
        }
    }
    const SHOP: &str = "
        CREATE TABLE customers(id INTEGER PRIMARY KEY, name TEXT);
        CREATE TABLE orders(id INTEGER PRIMARY KEY, customer_id INTEGER REFERENCES customers ON DELETE CASCADE, total REAL, cents INTEGER GENERATED ALWAYS AS (total*100) VIRTUAL, note TEXT);
        CREATE TABLE audit(event TEXT, at TEXT DEFAULT CURRENT_TIMESTAMP);
        CREATE TABLE stock(sku TEXT PRIMARY KEY, left INTEGER) WITHOUT ROWID;
        CREATE TRIGGER gone AFTER DELETE ON customers BEGIN INSERT INTO audit(event) VALUES('deleted '||old.name); UPDATE stock SET left=left+1; END;
        INSERT INTO customers VALUES(1,'Ada'),(2,'Lin');
        INSERT INTO orders(id,customer_id,total,note) VALUES(1,1,9.5,'a'),(2,1,3,'b'),(3,2,7,'c');
        INSERT INTO stock VALUES('mug',4);";
    async fn shop() -> (tempfile::TempDir, Sqlite) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shop.db").to_string_lossy().into_owned();
        let db = Sqlite::connect(path, false, true).await.unwrap();
        db.with(|c| c.execute_batch(SHOP).map_err(err))
            .await
            .unwrap();
        (dir, db)
    }
    async fn dump(db: &Sqlite) -> String {
        db.with(|c| {
            c.query_row("SELECT (SELECT group_concat(name) FROM customers)||(SELECT count(*) FROM orders)||(SELECT count(*) FROM audit)||(SELECT left FROM stock)", [], |r| r.get(0)).map_err(err)
        })
        .await
        .unwrap()
    }
    #[tokio::test]
    async fn shows_cascades_and_triggers_then_commits_only_the_approved_diff() {
        let (_dir, db) = shop().await;
        let before = dump(&db).await;
        let delete = dml("DELETE FROM customers WHERE id=1");
        let token = CancellationToken::new;
        let diff = db.rehearse(delete.clone(), None, token()).await.unwrap();
        assert_eq!((diff.reported, diff.complete), (1, true));
        let count = |name: &str| {
            let t = diff.tables.iter().find(|t| t.name == name).unwrap();
            t.rows.len()
        };
        assert_eq!(
            [
                count("customers"),
                count("orders"),
                count("audit"),
                count("stock")
            ],
            [1, 2, 1, 1]
        );
        let audit = diff.tables.iter().find(|t| t.name == "audit").unwrap();
        assert_eq!(audit.volatile, [1], "the clock column is not promised");
        let orders = diff.tables.iter().find(|t| t.name == "orders").unwrap();
        assert_eq!(orders.columns, ["id", "customer_id", "total", "note"]);
        assert_eq!(
            orders.rows[0].before.as_ref().unwrap()[3],
            Cell::Text("a".into())
        );
        assert_eq!(dump(&db).await, before, "a rehearsal changes nothing");

        let diff = Arc::new(diff);
        db.with(|c| {
            c.execute_batch("UPDATE orders SET note='edited' WHERE id=2")
                .map_err(err)
        })
        .await
        .unwrap();
        let drift = db.rehearse(delete.clone(), Some(diff), token()).await;
        assert!(drift.unwrap_err().message.contains("rows in orders differ"));
        assert_eq!(dump(&db).await, before, "a drifted commit changes nothing");

        let fresh = Arc::new(db.rehearse(delete.clone(), None, token()).await.unwrap());
        db.rehearse(delete, Some(fresh), token()).await.unwrap();
        assert_eq!(dump(&db).await, "Lin115");
    }
    #[tokio::test]
    async fn cancellation_failure_and_open_transactions_leave_data_untouched() {
        let (_dir, db) = shop().await;
        let before = dump(&db).await;
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            stop.cancel();
        });
        let slow = dml(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n) DELETE FROM customers WHERE id=1 OR id IN (SELECT i FROM n WHERE i<0)",
        );
        let error = db.rehearse(slow, None, cancel).await.unwrap_err();
        assert!(error.message.contains("cancelled"), "{}", error.message);
        assert_eq!(dump(&db).await, before);
        for sql in [
            "UPDATE orders SET customer_id=99",
            "INSERT OR ROLLBACK INTO customers VALUES(3,'x'),(1,'dup')",
        ] {
            assert!(
                db.rehearse(dml(sql), None, CancellationToken::new())
                    .await
                    .is_err()
            );
            assert_eq!(dump(&db).await, before);
        }
        db.with(|c| c.execute_batch("BEGIN").map_err(err))
            .await
            .unwrap();
        let refused = db
            .rehearse(dml("DELETE FROM orders"), None, CancellationToken::new())
            .await;
        assert!(refused.unwrap_err().message.contains("open transaction"));
    }
    #[tokio::test]
    async fn nets_out_repeated_and_replaced_rows() {
        let (_dir, db) = shop().await;
        let run = |sql: &str| db.rehearse(dml(sql), None, CancellationToken::new());
        let moved = run("UPDATE customers SET id=9 WHERE id=2").await;
        assert!(moved.is_err(), "the foreign key still protects orders");
        let all = run("DELETE FROM orders").await.unwrap();
        assert_eq!(
            all.tables[0].rows.len(),
            3,
            "an unfiltered DELETE is still recorded"
        );
        let replaced = run("INSERT OR REPLACE INTO stock VALUES('mug',9)")
            .await
            .unwrap();
        let row = &replaced.tables[0].rows[0];
        assert!(row.before.is_some() && row.after.is_some());
        let same = run("UPDATE orders SET note=note").await.unwrap();
        assert_eq!((same.reported, same.tables.len()), (3, 0));
    }
}
