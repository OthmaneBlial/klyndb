//! Every table changed by one write, including cascades and triggers.
//! Statistics name the tables. A second connection sharing the write's starting
//! snapshot still sees the old rows, so before and after images are exact.
use super::{Postgres, err, query_error};
use klyndb_driver_api::{
    rehearse::{Budget, Dml, MAX_ROWS, Rehearsal, TableDiff, pair_rows},
    *,
};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::task::JoinHandle;
use tokio_postgres::{Client, SimpleQueryMessage, error::SqlState};
use tokio_util::sync::CancellationToken;

const CANCELLED: &str = "Rehearsal cancelled. Nothing was changed.";
const LIMITS: &str = "SET LOCAL lock_timeout='5s'; SET LOCAL statement_timeout='60s';";
/// Rows locked or updated earlier also carry an xmax; bound how many we examine.
const MAX_CANDIDATES: usize = 200_000;

struct Snapshot {
    client: Client,
    worker: JoinHandle<()>,
}
impl Drop for Snapshot {
    fn drop(&mut self) {
        self.worker.abort();
    }
}
async fn select(client: &Client, sql: &str) -> Result<(Vec<String>, Vec<Row>, u64)> {
    let (mut columns, mut rows, mut count) = (vec![], vec![], 0);
    for message in client.simple_query(sql).await.map_err(err)? {
        match message {
            SimpleQueryMessage::RowDescription(names) => {
                columns = names.iter().map(|c| c.name().into()).collect();
            }
            SimpleQueryMessage::Row(row) => rows.push(
                (0..row.len())
                    .map(|i| row.get(i).map_or(Cell::Null, |v| Cell::Text(v.into())))
                    .collect(),
            ),
            SimpleQueryMessage::CommandComplete(n) => count = n,
            _ => {}
        }
    }
    Ok((columns, rows, count))
}
/// Counters may still hold unflushed earlier transactions, hence the baseline.
async fn counters(client: &Client) -> Result<HashMap<u32, i64>> {
    Ok(client
        .query("SELECT relid,n_tup_ins+n_tup_upd+n_tup_del FROM pg_catalog.pg_stat_xact_user_tables WHERE n_tup_ins+n_tup_upd+n_tup_del>0", &[])
        .await
        .map_err(err)?
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect())
}
fn tid_array(ctids: &[String]) -> String {
    let items: Vec<_> = ctids.iter().map(|c| format!("\"{c}\"")).collect();
    format!("'{{{}}}'::pg_catalog.tid[]", items.join(","))
}
async fn table_diff(
    client: &Client,
    old: &Client,
    oid: u32,
    warnings: &mut Vec<String>,
    budget: &mut Budget,
) -> Result<Option<TableDiff>> {
    let row = client
        .query_one("SELECT n.nspname::text,c.relname::text,c.relpersistence::text,pg_catalog.row_security_active(c.oid) FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE c.oid=$1", &[&oid])
        .await
        .map_err(err)?;
    let (schema, name): (String, String) = (row.get(0), row.get(1));
    if row.get::<_, String>(2) == "t" {
        warnings.push(format!("Changes to temporary table {name} are not shown."));
        return Ok(None);
    }
    if row.get(3) {
        warnings.push(format!(
            "Row-level security applies to {name}: changed rows hidden from you are not shown."
        ));
    }
    let unreadable = |e: Error| {
        Error::new(format!(
            "This write also changes {schema}.{name}, which could not be read: {} Nothing was changed.",
            e.message
        ))
    };
    let from = format!(
        "FROM ONLY {}.{}",
        quote_identifier(&schema),
        quote_identifier(&name)
    );
    // A visible row whose xmin is not older than this transaction was written by it.
    let (mut columns, after, _) = select(
        client,
        &format!(
            "SELECT * {from} WHERE pg_catalog.age(xmin)<=0 LIMIT {}",
            MAX_ROWS + 1
        ),
    )
    .await
    .map_err(unreadable)?;
    for row in &after {
        budget.add(row)?;
    }
    let (_, candidates, _) = select(
        old,
        &format!(
            "SELECT ctid {from} WHERE xmax<>0 LIMIT {}",
            MAX_CANDIDATES + 1
        ),
    )
    .await
    .map_err(unreadable)?;
    if candidates.len() > MAX_CANDIDATES || after.len() > MAX_ROWS {
        return Err(Error::new(format!(
            "Too many rows changed or locked in {schema}.{name} to rehearse. Narrow the write. Nothing was changed."
        )));
    }
    let mut candidates: Vec<String> = candidates.iter().map(|r| r[0].text()).collect();
    let mut before = vec![];
    for chunk in candidates.chunks_mut(5000) {
        // Still visible at the same place: only locked, for example by a foreign key check.
        let (_, kept, _) = select(
            client,
            &format!("SELECT ctid {from} WHERE ctid=ANY({})", tid_array(chunk)),
        )
        .await?;
        let kept: std::collections::HashSet<_> = kept.iter().map(|r| r[0].text()).collect();
        let gone: Vec<_> = chunk
            .iter()
            .filter(|c| !kept.contains(*c))
            .cloned()
            .collect();
        if gone.is_empty() {
            continue;
        }
        let (names, rows, _) = select(
            old,
            &format!("SELECT * {from} WHERE ctid=ANY({})", tid_array(&gone)),
        )
        .await?;
        for row in &rows {
            budget.add(row)?;
        }
        columns = names;
        before.extend(rows);
    }
    let keys: Vec<String> = client
        .query("SELECT a.attname::text FROM pg_catalog.pg_index i JOIN pg_catalog.pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=ANY(i.indkey) WHERE i.indrelid=$1 AND i.indisprimary", &[&oid])
        .await
        .map_err(err)?
        .iter()
        .map(|r| r.get(0))
        .collect();
    let key: Vec<_> = (0..columns.len())
        .filter(|&i| keys.contains(&columns[i]))
        .collect();
    if key.is_empty() && !before.is_empty() && !after.is_empty() {
        warnings.push(format!(
            "{name} has no primary key: updated rows appear as removed and added."
        ));
    }
    let rows = pair_rows(&key, before, after);
    Ok((!rows.is_empty()).then_some(TableDiff {
        schema,
        name,
        columns,
        key,
        volatile: vec![],
        rows,
    }))
}
/// Execute inside a new transaction, which stays open when this succeeds.
async fn attempt(pg: &Postgres, dml: &Dml, cancel: &CancellationToken) -> Result<Rehearsal> {
    let check = || {
        if cancel.is_cancelled() {
            Err(Error::new(CANCELLED))
        } else {
            Ok(())
        }
    };
    let client = &pg.client;
    client
        .batch_execute(&format!(
            "BEGIN ISOLATION LEVEL REPEATABLE READ READ WRITE; {LIMITS}"
        ))
        .await
        .map_err(err)?;
    let id: String = client
        .query_one("SELECT pg_catalog.pg_export_snapshot()", &[])
        .await
        .map_err(err)?
        .get(0);
    let (old, connection) = pg.config.connect(pg.tls.clone()).await.map_err(|e| {
        Error::new(format!(
            "Rehearse needs a second connection to read the old rows: {}",
            err(e).message
        ))
    })?;
    let old = Snapshot {
        client: old,
        worker: tokio::spawn(async move {
            let _ = connection.await;
        }),
    };
    old.client
        .batch_execute(&format!(
            "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY; SET TRANSACTION SNAPSHOT '{id}'; {LIMITS}"
        ))
        .await
        .map_err(err)?;
    // Identical text output on both connections, whatever the session settings are.
    let settings = client
        .query("SELECT name,current_setting(name) FROM (VALUES('DateStyle'),('IntervalStyle'),('TimeZone'),('extra_float_digits'),('bytea_output'),('role')) s(name)", &[])
        .await
        .map_err(err)?;
    for setting in &settings {
        old.client
            .execute(
                "SELECT pg_catalog.set_config($1,$2,true)",
                &[&setting.get::<_, String>(0), &setting.get::<_, String>(1)],
            )
            .await
            .map_err(err)?;
    }
    let tracked: String = client
        .query_one("SELECT pg_catalog.current_setting('track_counts')", &[])
        .await
        .map_err(err)?
        .get(0);
    if tracked != "on" {
        return Err(Error::new(
            "Rehearse needs track_counts=on to find every changed table",
        ));
    }
    let baseline = counters(client).await?;
    check()?;
    let mut reported = 0;
    for message in client
        .simple_query(&dml.sql)
        .await
        .map_err(|e| query_error(e, &dml.sql, pg.server_sql_ascii))?
    {
        if let SimpleQueryMessage::CommandComplete(n) = message {
            reported = n;
        }
    }
    // Deferred triggers and constraints would otherwise act only at COMMIT.
    client
        .batch_execute("SET CONSTRAINTS ALL IMMEDIATE")
        .await
        .map_err(err)?;
    let mut changed: Vec<_> = counters(client)
        .await?
        .into_iter()
        .filter(|(oid, n)| baseline.get(oid).is_none_or(|before| n > before))
        .map(|(oid, _)| oid)
        .collect();
    changed.sort_unstable();
    let (mut tables, mut hidden, mut budget) = (vec![], vec![], Budget::default());
    for oid in changed {
        check()?;
        tables.extend(table_diff(client, &old.client, oid, &mut hidden, &mut budget).await?);
    }
    let complete = !hidden.iter().any(|w| w.ends_with("are not shown."));
    hidden.push("Sequences keep advancing, and effects outside this database (for example dblink or untrusted functions) are not undone by a rollback.".into());
    Ok(Rehearsal {
        reported,
        complete,
        warnings: hidden,
        tables,
    })
}
async fn run(
    pg: &Postgres,
    dml: &Dml,
    approved: Option<&Rehearsal>,
    cancel: &CancellationToken,
    committing: &AtomicBool,
) -> Result<Rehearsal> {
    let mut first = attempt(pg, dml, cancel).await?;
    if let Some(approved) = approved {
        if let Some(reason) = approved.drift(&first) {
            return Err(Error::new(format!(
                "Not committed: {reason}. Nothing was changed. Rehearse again to review the new result."
            )));
        }
        committing.store(true, Ordering::SeqCst);
        if cancel.is_cancelled() {
            return Err(Error::new(CANCELLED));
        }
        if pg.client.batch_execute("COMMIT").await.is_err() {
            pg.worker.abort();
            return Err(Error::new(
                "Commit could not be confirmed; connection closed. Verify the data before retrying.",
            ));
        }
        return Ok(first);
    }
    pg.client.batch_execute("ROLLBACK").await.map_err(err)?;
    if first.writes_values() {
        if first.contains_clock() {
            tokio::time::sleep(Duration::from_millis(1100)).await;
        }
        first.mark_volatile(&attempt(pg, dml, cancel).await?)?;
    }
    Ok(first)
}
pub(super) async fn rehearse(
    pg: &Postgres,
    dml: &Dml,
    approved: Option<&Rehearsal>,
    cancel: CancellationToken,
) -> Result<Rehearsal> {
    // SAVEPOINT succeeds only inside a transaction, and never changes one.
    match pg.client.batch_execute("SAVEPOINT klyndb_rehearse").await {
        Err(e) if e.code() == Some(&SqlState::NO_ACTIVE_SQL_TRANSACTION) => {}
        result => {
            if result.is_ok() {
                pg.client
                    .batch_execute("RELEASE SAVEPOINT klyndb_rehearse")
                    .await
                    .map_err(err)?;
            }
            return Err(Error::new(
                "Commit or roll back the open transaction before rehearsing",
            ));
        }
    }
    let committing = AtomicBool::new(false);
    let mut operation = Box::pin(run(pg, dml, approved, &cancel, &committing));
    let result = tokio::select! {
        biased;
        result = &mut operation => result,
        _ = cancel.cancelled() => {
            if !committing.load(Ordering::SeqCst) {
                pg.request_cancel().await?;
            }
            tokio::time::timeout(Duration::from_secs(10), operation.as_mut())
                .await
                .unwrap_or_else(|_| Err(Error::new(CANCELLED)))
        }
    };
    drop(operation);
    // Ends whatever is still open; outside a transaction this is only a notice.
    let cleanup =
        tokio::time::timeout(Duration::from_secs(5), pg.client.batch_execute("ROLLBACK")).await;
    if !matches!(cleanup, Ok(Ok(()))) {
        // The server rolls back when its connection disappears.
        pg.worker.abort();
    }
    match result {
        Err(_) if cancel.is_cancelled() && !committing.load(Ordering::SeqCst) => {
            Err(Error::new(CANCELLED))
        }
        result => result,
    }
}
