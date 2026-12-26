use super::{columns, editable, err, quote, stream};
use async_trait::async_trait;
use klyndb_driver_api::{
    rehearse::{
        Dml, MAX_ROWS, Rehearsal, TargetSession, TargetTable, capture_target, collect, key_literal,
    },
    *,
};
use mysql_async::{Conn, consts::StatusFlags, prelude::Queryable};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

struct Native<'a> {
    conn: &'a mut Conn,
    cancel: &'a CancellationToken,
}
impl Native<'_> {
    async fn run(&mut self, sql: String) -> Result<(Vec<Row>, u64)> {
        let (output, input) = mpsc::channel(4);
        let (streamed, collected) = tokio::join!(
            stream(
                self.conn,
                sql,
                output,
                CancellationToken::new(),
                MAX_ROWS * 2 + 1
            ),
            collect(input)
        );
        streamed?;
        collected
    }
}
#[async_trait]
impl TargetSession for Native<'_> {
    async fn rows(&mut self, sql: String) -> Result<Vec<Row>> {
        check(self.cancel)?;
        Ok(self.run(sql).await?.0)
    }
    async fn write(&mut self, sql: String) -> Result<u64> {
        check(self.cancel)?;
        Ok(self.run(sql).await?.1)
    }
}
fn check(cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() {
        Err(Error::new("Rehearsal cancelled. Nothing was changed."))
    } else {
        Ok(())
    }
}
/// Hexadecimal literals are independent of the session's quoting mode.
fn literal(cell: &Cell) -> Result<String> {
    match cell {
        Cell::Binary(v) if !v.is_empty() => Ok(format!("0x{v}")),
        _ => key_literal(cell, |text| {
            if text.is_empty() {
                "''".into()
            } else {
                format!("_utf8mb4 0x{}", hex::encode(text))
            }
        }),
    }
}
async fn attempt(
    conn: &mut Conn,
    dml: &Dml,
    table: &Table,
    cancel: &CancellationToken,
) -> Result<Rehearsal> {
    conn.query_drop("START TRANSACTION").await.map_err(err)?;
    let qualified = format!("{}.{}", quote(&table.schema), quote(&table.name));
    // Holds the metadata lock, so engine, columns and triggers cannot change underneath.
    conn.query_drop(format!("SELECT * FROM {qualified} LIMIT 0"))
        .await
        .map_err(err)?;
    if !editable(conn, table).await? {
        return Err(Error::new(
            "Rehearse needs an InnoDB base table: other engines cannot roll back",
        ));
    }
    let unsafe_trigger: Option<u8> = conn
        .exec_first("SELECT 1 FROM information_schema.TRIGGERS WHERE EVENT_OBJECT_SCHEMA=? AND EVENT_OBJECT_TABLE=? AND EXISTS(SELECT 1 FROM information_schema.TABLES WHERE TABLE_TYPE='BASE TABLE' AND ENGINE<>'InnoDB' AND TABLE_SCHEMA NOT IN ('mysql','sys','performance_schema','information_schema')) LIMIT 1", (&table.schema, &table.name))
        .await
        .map_err(err)?;
    if unsafe_trigger.is_some() {
        return Err(Error::new(
            "This table has triggers and the server also has non-InnoDB tables, whose changes would survive a rollback. Rehearse refuses this write.",
        ));
    }
    let columns = columns(conn, table).await?;
    let mut rehearsal = capture_target(
        &mut Native { conn, cancel },
        dml,
        TargetTable {
            table,
            columns: &columns,
            top: String::new(),
            suffix: format!(" LIMIT {} FOR UPDATE", MAX_ROWS + 1),
            hint: "",
            quote,
            literal,
        },
    )
    .await?;
    rehearsal.warnings.push(
        "AUTO_INCREMENT values keep advancing, and external effects are not undone by a rollback."
            .into(),
    );
    Ok(rehearsal)
}
async fn run(
    conn: &mut Conn,
    dml: &Dml,
    table: &Table,
    approved: Option<&Rehearsal>,
    cancel: &CancellationToken,
    committing: &AtomicBool,
) -> Result<Rehearsal> {
    let mut first = attempt(conn, dml, table, cancel).await?;
    if let Some(approved) = approved {
        if let Some(reason) = approved.drift(&first) {
            return Err(Error::new(format!(
                "Not committed: {reason}. Nothing was changed. Rehearse again to review the new result."
            )));
        }
        committing.store(true, Ordering::SeqCst);
        check(cancel)?;
        conn.query_drop("COMMIT AND NO CHAIN NO RELEASE")
            .await
            .map_err(err)?;
        return Ok(first);
    }
    conn.query_drop("ROLLBACK AND NO CHAIN NO RELEASE")
        .await
        .map_err(err)?;
    if first.writes_values() {
        if first.contains_clock() {
            tokio::time::sleep(Duration::from_millis(1100)).await;
        }
        first.mark_volatile(&attempt(conn, dml, table, cancel).await?)?;
    }
    Ok(first)
}
/// Sets `poison` when the rollback could not be confirmed.
pub(super) async fn rehearse(
    conn: &mut Conn,
    dml: &Dml,
    approved: Option<&Rehearsal>,
    cancel: &CancellationToken,
    committing: &AtomicBool,
    poison: &AtomicBool,
) -> Result<Rehearsal> {
    let (database, timeout): (Option<String>, u64) = conn
        .query_first("SELECT DATABASE(),@@innodb_lock_wait_timeout")
        .await
        .map_err(err)?
        .ok_or_else(|| Error::new("Session settings are unavailable"))?;
    let status = conn
        .last_ok_packet()
        .map(|p| p.status_flags())
        .unwrap_or_default();
    if status.contains(StatusFlags::SERVER_STATUS_IN_TRANS) {
        return Err(Error::new(
            "Commit or roll back the open transaction before rehearsing",
        ));
    }
    let table = Table {
        schema: dml
            .schema
            .clone()
            .or(database)
            .ok_or_else(|| Error::new("Choose a database or qualify the table name"))?,
        name: dml.table.clone().ok_or_else(|| {
            Error::new(
                "On this engine, Rehearse supports plain single-table INSERT, UPDATE and DELETE",
            )
        })?,
        kind: "table".into(),
    };
    conn.query_drop("SET SESSION innodb_lock_wait_timeout=5")
        .await
        .map_err(err)?;
    let result = run(conn, dml, &table, approved, cancel, committing).await;
    let ended = conn
        .query_drop("ROLLBACK AND NO CHAIN NO RELEASE")
        .await
        .is_ok()
        && conn.get_warnings() == 0;
    let restored = conn
        .query_drop(format!("SET SESSION innodb_lock_wait_timeout={timeout}"))
        .await
        .is_ok();
    if !ended || !restored {
        poison.store(true, Ordering::SeqCst);
    }
    if !ended && result.is_err() {
        return Err(Error::new(
            "The rollback could not be confirmed; connection closed. Verify the data before retrying.",
        ));
    }
    result
}
