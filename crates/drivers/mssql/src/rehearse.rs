use super::{NativeClient, edit, identifier, literal as text_literal};
use async_trait::async_trait;
use klyndb_driver_api::{
    rehearse::{Dml, MAX_ROWS, Rehearsal, TargetSession, TargetTable, capture_target, key_literal},
    *,
};
use std::time::Duration;
use tiberius::Query;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

struct Native<'a> {
    client: &'a mut NativeClient,
    deadline: Instant,
    poison: &'a mut bool,
    cancel: &'a CancellationToken,
}
impl Native<'_> {
    async fn command(&mut self, sql: impl Into<String>) -> Result<()> {
        edit::command(
            self.client,
            sql.into(),
            self.deadline,
            self.poison,
            self.cancel,
        )
        .await
    }
    async fn query(&mut self, sql: String) -> Result<Vec<Row>> {
        edit::run(
            self.client,
            Query::new(sql),
            self.deadline,
            self.poison,
            self.cancel,
        )
        .await
    }
    async fn attempt(&mut self, dml: &Dml, table: &Table) -> Result<Rehearsal> {
        self.command("BEGIN TRANSACTION").await?;
        if !edit::decode_editable(self.query(edit::editable_sql(table)).await?) {
            return Err(Error::new(
                "Rehearse needs a disk-based base table without INSTEAD OF triggers",
            ));
        }
        let columns = edit::decode_columns(self.query(edit::column_sql(table)).await?);
        let mut rehearsal = capture_target(
            self,
            dml,
            TargetTable {
                table,
                columns: &columns,
                top: format!("TOP ({}) ", MAX_ROWS + 1),
                suffix: String::new(),
                hint: " WITH (UPDLOCK,HOLDLOCK)",
                quote: identifier,
                literal,
            },
        )
        .await?;
        let state = self.query("SELECT @@TRANCOUNT".into()).await?;
        if state.first().map(|r| r[0].text()).as_deref() != Some("1") {
            *self.poison = true;
            return Err(Error::new(
                "A trigger ended the transaction itself; connection closed. Verify the data.",
            ));
        }
        rehearsal.warnings.push(
            "IDENTITY values and sequences keep advancing, and external effects are not undone by a rollback."
                .into(),
        );
        Ok(rehearsal)
    }
    async fn run(
        &mut self,
        dml: &Dml,
        table: &Table,
        approved: Option<&Rehearsal>,
    ) -> Result<Rehearsal> {
        let mut first = self.attempt(dml, table).await?;
        if let Some(approved) = approved {
            if let Some(reason) = approved.drift(&first) {
                return Err(Error::new(format!(
                    "Not committed: {reason}. Nothing was changed. Rehearse again to review the new result."
                )));
            }
            if self.cancel.is_cancelled() {
                return Err(Error::new("Rehearsal cancelled"));
            }
            // Never interrupt COMMIT: an unknown acknowledgement closes the session.
            let deadline = Instant::now() + Duration::from_secs(10);
            let committed = edit::command(
                self.client,
                "COMMIT TRANSACTION".into(),
                deadline,
                self.poison,
                &CancellationToken::new(),
            )
            .await;
            if committed.is_err() {
                *self.poison = true;
                return Err(Error::new(
                    "Commit could not be confirmed. Connection closed; verify the data before retrying.",
                ));
            }
            return Ok(first);
        }
        self.command("ROLLBACK TRANSACTION").await?;
        if first.writes_values() {
            if first.contains_clock() {
                tokio::time::sleep(Duration::from_millis(1100)).await;
            }
            first.mark_volatile(&self.attempt(dml, table).await?)?;
        }
        Ok(first)
    }
}
#[async_trait]
impl TargetSession for Native<'_> {
    async fn rows(&mut self, sql: String) -> Result<Vec<Row>> {
        self.query(sql).await
    }
    async fn write(&mut self, sql: String) -> Result<u64> {
        // The newline ends a trailing line comment; the count is the batch's last row.
        let rows = self.query(format!("{sql}\n;SELECT ROWCOUNT_BIG()")).await?;
        rows.last()
            .and_then(|r| r.first())
            .and_then(|c| c.text().parse().ok())
            .ok_or_else(|| Error::new("SQL Server did not report the changed row count"))
    }
}
fn literal(cell: &Cell) -> Result<String> {
    match cell {
        Cell::Binary(v) => Ok(format!("0x{v}")),
        _ => key_literal(cell, text_literal),
    }
}
/// Sets `poison` when the rollback could not be confirmed.
pub(super) async fn rehearse(
    client: &mut NativeClient,
    dml: &Dml,
    approved: Option<&Rehearsal>,
    cancel: &CancellationToken,
    poison: &mut bool,
) -> Result<Rehearsal> {
    let mut native = Native {
        client,
        deadline: Instant::now() + Duration::from_secs(60),
        poison,
        cancel,
    };
    let state = native
        .query("SELECT @@TRANCOUNT,@@OPTIONS & 2,SCHEMA_NAME(),@@LOCK_TIMEOUT".into())
        .await?;
    let state = state
        .first()
        .filter(|r| r.len() == 4)
        .ok_or_else(|| Error::new("Session settings are unavailable"))?;
    if state[0].text() != "0" || state[1].text() != "0" {
        return Err(Error::new(
            "Finish the open transaction and turn IMPLICIT_TRANSACTIONS off before rehearsing",
        ));
    }
    let table = Table {
        schema: dml.schema.clone().unwrap_or_else(|| state[2].text()),
        name: dml.table.clone().ok_or_else(|| {
            Error::new(
                "On this engine, Rehearse supports plain single-table INSERT, UPDATE and DELETE",
            )
        })?,
        kind: "table".into(),
    };
    let timeout = state[3].text();
    native.command("SET LOCK_TIMEOUT 5000").await?;
    let result = native.run(dml, &table, approved).await;
    if !*native.poison {
        let cleanup = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        let sql = format!("IF @@TRANCOUNT>0 ROLLBACK TRANSACTION; SET LOCK_TIMEOUT {timeout}");
        if edit::command(native.client, sql, deadline, native.poison, &cleanup)
            .await
            .is_err()
        {
            *native.poison = true;
        }
    }
    result.map_err(|e| {
        if cancel.is_cancelled() {
            Error::new("Rehearsal cancelled. Nothing was changed.")
        } else {
            e
        }
    })
}
