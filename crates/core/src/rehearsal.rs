use crate::{Engine, error};
use klyndb_connections::SavedRehearsal;
use klyndb_driver_api::{Error, Result, rehearse::Rehearsal};
use serde::Serialize;
use std::{sync::Arc, time::Duration, time::Instant};
use tokio_util::sync::CancellationToken;

pub const EDITOR: &str = "editor";

#[derive(Clone, Debug, Serialize)]
pub struct RehearsalRecord {
    pub id: String,
    pub connection: String,
    pub sql: String,
    pub origin: String,
    pub result: Rehearsal,
}
impl TryFrom<SavedRehearsal> for RehearsalRecord {
    type Error = Error;
    fn try_from(saved: SavedRehearsal) -> Result<Self> {
        let result = saved
            .result
            .ok_or_else(|| Error::new("This rehearsal is finished. Rehearse again."))?;
        Ok(Self {
            id: saved.id,
            connection: saved.connection,
            sql: saved.sql,
            origin: saved.origin,
            result: serde_json::from_str(&result).map_err(error)?,
        })
    }
}
/// Create the synthetic shop database used for a first rehearsal, keeping an existing one.
pub fn create_sample(path: &std::path::Path) -> Result<()> {
    let mut db = rusqlite::Connection::open(path).map_err(error)?;
    let used: bool = db
        .query_row("SELECT count(*)>0 FROM sqlite_schema", [], |r| r.get(0))
        .map_err(error)?;
    if used {
        return Ok(());
    }
    let tx = db.transaction().map_err(error)?;
    tx.execute_batch(include_str!("sample.sql"))
        .map_err(error)?;
    tx.commit().map_err(error)
}
impl Engine {
    async fn run_rehearsal(
        &self,
        connection: &str,
        sql: &str,
        approved: Option<Arc<Rehearsal>>,
        timeout_seconds: u64,
    ) -> Result<Rehearsal> {
        if !(1..=3600).contains(&timeout_seconds) {
            return Err(Error::new("Timeout must be 1–3600 seconds"));
        }
        let (driver, engine) = {
            let sessions = self.sessions.lock().await;
            let open = sessions
                .get(connection)
                .ok_or_else(|| Error::new("Connect to the database first"))?;
            if open.config.read_only {
                return Err(Error::new(
                    "This connection is read-only, so its writes cannot be rehearsed",
                ));
            }
            if !open.driver.capabilities().rehearse {
                return Err(Error::new("Rehearse is not available for this database"));
            }
            (open.driver.clone(), open.config.engine.clone())
        };
        let dml = klyndb_query::rehearsable(sql, &engine)?;
        let cancel = CancellationToken::new();
        {
            let mut running = self.rehearsing.lock().map_err(error)?;
            if running.contains_key(connection) {
                return Err(Error::new(
                    "Another rehearsal is running on this connection",
                ));
            }
            running.insert(connection.into(), cancel.clone());
        }
        // Detached, so a dropped caller can never leave a transaction half finished.
        let mut task = tokio::spawn({
            let cancel = cancel.clone();
            async move { driver.rehearse(dml, approved, cancel).await }
        });
        let limit = Duration::from_secs(timeout_seconds);
        let mut timed_out = false;
        let result = match tokio::time::timeout(limit, &mut task).await {
            Ok(result) => result,
            Err(_) => {
                timed_out = true;
                cancel.cancel();
                task.await
            }
        };
        self.rehearsing.lock().map_err(error)?.remove(connection);
        match result.map_err(error)? {
            Err(e) if timed_out && !e.message.contains("connection closed") => {
                Err(Error::new(format!(
                    "Rehearsal timed out after {timeout_seconds} seconds. Nothing was changed."
                )))
            }
            result => result,
        }
    }
    /// Run one write, record every changed row, roll back, and keep the diff for review.
    pub async fn rehearse(
        &self,
        connection: &str,
        sql: &str,
        origin: &str,
        timeout_seconds: u64,
    ) -> Result<RehearsalRecord> {
        let result = self
            .run_rehearsal(connection, sql, None, timeout_seconds)
            .await?;
        let record = RehearsalRecord {
            id: uuid::Uuid::new_v4().to_string(),
            connection: connection.into(),
            sql: sql.into(),
            origin: origin.into(),
            result,
        };
        self.store.add_rehearsal(&SavedRehearsal {
            id: record.id.clone(),
            connection: record.connection.clone(),
            sql: record.sql.clone(),
            origin: record.origin.clone(),
            state: "ready".into(),
            result: Some(serde_json::to_string(&record.result).map_err(error)?),
        })?;
        Ok(record)
    }
    /// Re-run an approved rehearsal and commit only if it still changes the same rows.
    pub async fn commit_rehearsal(&self, id: &str, timeout_seconds: u64) -> Result<Rehearsal> {
        let record = RehearsalRecord::try_from(self.store.rehearsal(id)?)?;
        // Fail before consuming the approval when the session is simply not open.
        self.driver(&record.connection).await?;
        self.store.move_rehearsal(id, "ready", "committing")?;
        let began = Instant::now();
        let approved = Some(Arc::new(record.result));
        let outcome = self
            .run_rehearsal(&record.connection, &record.sql, approved, timeout_seconds)
            .await;
        let message = outcome.as_ref().err().map(|e| e.message.as_str());
        self.store.move_rehearsal(
            id,
            "committing",
            if message.is_some() {
                "failed"
            } else {
                "committed"
            },
        )?;
        let elapsed = began.elapsed().as_millis() as u64;
        self.store
            .add_history(&record.connection, &record.sql, message, elapsed)?;
        outcome
    }
    pub fn discard_rehearsal(&self, id: &str) -> Result<()> {
        self.store.move_rehearsal(id, "ready", "discarded")
    }
    /// Agent rehearsals waiting for a human. Editor ones stay in their own tab.
    pub fn pending_rehearsals(&self) -> Result<Vec<RehearsalRecord>> {
        self.store
            .ready_rehearsals()?
            .into_iter()
            .filter(|r| r.origin != EDITOR)
            .map(TryInto::try_into)
            .collect()
    }
    pub fn cancel_rehearsal(&self, connection: &str) -> Result<()> {
        if let Some(cancel) = self.rehearsing.lock().map_err(error)?.get(connection) {
            cancel.cancel();
        }
        Ok(())
    }
}
