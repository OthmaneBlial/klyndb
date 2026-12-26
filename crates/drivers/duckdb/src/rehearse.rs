use super::{err, inspect, stream, transaction_state};
use async_trait::async_trait;
use duckdb::Connection;
use futures_util::FutureExt;
use klyndb_driver_api::{
    rehearse::{
        Dml, MAX_ROWS, Rehearsal, TargetSession, TargetTable, capture_target, collect, key_literal,
    },
    *,
};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

struct Native<'a> {
    // Exclusive, because a shared DuckDB connection cannot cross threads.
    conn: &'a mut Connection,
    cancel: &'a CancellationToken,
}
impl Native<'_> {
    fn run(&mut self, sql: String) -> Result<(Vec<Row>, u64)> {
        let runtime = tokio::runtime::Handle::current();
        let (output, input) = mpsc::channel(4);
        let collected = runtime.spawn(collect(input));
        stream(
            self.conn,
            sql,
            output,
            self.cancel.clone(),
            MAX_ROWS * 2 + 1,
        )?;
        runtime.block_on(collected).map_err(err)?
    }
}
// Native calls block, so these futures never wait.
#[async_trait]
impl TargetSession for Native<'_> {
    async fn rows(&mut self, sql: String) -> Result<Vec<Row>> {
        Ok(self.run(sql)?.0)
    }
    async fn write(&mut self, sql: String) -> Result<u64> {
        Ok(self.run(sql)?.1)
    }
}
fn literal(cell: &Cell) -> Result<String> {
    key_literal(cell, |text| format!("'{}'", text.replace('\'', "''")))
}
fn attempt(
    conn: &mut Connection,
    dml: &Dml,
    table: &Table,
    cancel: &CancellationToken,
) -> Result<Rehearsal> {
    conn.execute_batch("BEGIN").map_err(err)?;
    let info = inspect(conn, table, false)?;
    if !info.editable {
        return Err(Error::new("Rehearse needs a DuckDB base table"));
    }
    let mut session = Native { conn, cancel };
    let mut rehearsal = capture_target(
        &mut session,
        dml,
        TargetTable {
            table,
            columns: &info.columns,
            top: String::new(),
            suffix: format!(" LIMIT {}", MAX_ROWS + 1),
            hint: "",
            quote: quote_identifier,
            literal,
        },
    )
    .now_or_never()
    .ok_or_else(|| Error::new("DuckDB rehearsal did not finish"))??;
    // DuckDB has neither triggers nor cascading foreign keys.
    rehearsal.warnings = vec!["Sequences keep advancing after a rollback.".into()];
    Ok(rehearsal)
}
/// Returns whether an unconfirmed rollback requires closing the session.
pub(super) fn rehearse(
    conn: &mut Connection,
    dml: &Dml,
    approved: Option<&Rehearsal>,
    cancel: CancellationToken,
) -> (Result<Rehearsal>, bool) {
    match transaction_state(conn) {
        Ok(TransactionState::Idle) => {}
        Ok(_) => {
            return (
                Err(Error::new(
                    "Commit or roll back the open transaction before rehearsing",
                )),
                false,
            );
        }
        Err(e) => return (Err(e), false),
    }
    let result = (|| {
        let table = Table {
            schema: match &dml.schema {
                Some(schema) => schema.clone(),
                None => conn
                    .query_row("SELECT current_schema()", [], |r| r.get(0))
                    .map_err(err)?,
            },
            name: dml.table.clone().ok_or_else(|| {
                Error::new("On this engine, Rehearse supports plain single-table INSERT, UPDATE and DELETE")
            })?,
            kind: "table".into(),
        };
        let mut first = attempt(conn, dml, &table, &cancel)?;
        if let Some(approved) = approved {
            if let Some(reason) = approved.drift(&first) {
                return Err(Error::new(format!(
                    "Not committed: {reason}. Nothing was changed. Rehearse again to review the new result."
                )));
            }
            if cancel.is_cancelled() {
                return Err(Error::new("Query cancelled"));
            }
            conn.execute_batch("COMMIT").map_err(err)?;
            return Ok(first);
        }
        conn.execute_batch("ROLLBACK").map_err(err)?;
        if first.writes_values() {
            if first.contains_clock() {
                std::thread::sleep(Duration::from_millis(1100));
            }
            first.mark_volatile(&attempt(conn, dml, &table, &cancel)?)?;
        }
        Ok(first)
    })();
    let ended = conn.execute_batch("ROLLBACK").is_ok()
        || transaction_state(conn).is_ok_and(|state| state == TransactionState::Idle);
    let result = result.map_err(|e| {
        if cancel.is_cancelled() {
            Error::new("Rehearsal cancelled. Nothing was changed.")
        } else {
            e
        }
    });
    (result, !ended)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DuckDb;
    use klyndb_driver_api::rehearse::DmlKind;
    #[tokio::test]
    async fn target_diff_rolls_back_and_detects_drift() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.duckdb").to_string_lossy().into_owned();
        let db = DuckDb::connect(path, false, true).await.unwrap();
        let sql = |text: &'static str| db.with(move |c| c.execute_batch(text).map_err(err));
        sql("CREATE TABLE t(id INT PRIMARY KEY, v VARCHAR); INSERT INTO t VALUES(1,'a'),(2,'b'),(3,'c')").await.unwrap();
        let dump = || {
            db.with(|c| {
                c.query_row("SELECT string_agg(id||v,',' ORDER BY id) FROM t", [], |r| {
                    r.get::<_, String>(0)
                })
                .map_err(err)
            })
        };
        let update = Dml {
            sql: "UPDATE t SET v='z' WHERE id<3".into(),
            kind: DmlKind::Update,
            schema: None,
            table: Some("t".into()),
            source: Some("t".into()),
            filter: Some("id<3".into()),
        };
        let run = |approved| db.rehearse(update.clone(), approved, CancellationToken::new());
        let diff = std::sync::Arc::new(run(None).await.unwrap());
        assert_eq!(
            (diff.reported, diff.tables[0].rows.len(), diff.complete),
            (2, 2, false)
        );
        assert_eq!(dump().await.unwrap(), "1a,2b,3c");
        sql("UPDATE t SET v='q' WHERE id=2").await.unwrap();
        assert!(run(Some(diff)).await.is_err());
        assert_eq!(dump().await.unwrap(), "1a,2q,3c");
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(db.rehearse(update.clone(), None, cancel).await.is_err());
        let fresh = std::sync::Arc::new(run(None).await.unwrap());
        run(Some(fresh)).await.unwrap();
        assert_eq!(dump().await.unwrap(), "1z,2z,3c");
    }
}
