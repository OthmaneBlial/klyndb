# Rehearse a write

Write one `INSERT`, `UPDATE` or `DELETE` and press **Rehearse** (Cmd/Ctrl+Shift+Enter).

1. Klyndb opens a transaction, runs the statement and records the rows it changed.
2. It rolls back. If the write produces new values, it runs a second time, also rolled back, to learn which ones differ on every run: clocks, sequences, random values. Those show as *(new value each run)*.
3. You read the diff, copy it as Markdown, discard it, or commit.
4. **Commit** runs the statement again in a new transaction and compares it with the diff you approved. Any difference rolls it back with the name of the table that drifted.

Rehearsing really executes the statement. It takes the same locks for as long as it runs, up to your query timeout, and gives up on a blocked lock after about five seconds. **Cancel** stops it and leaves the data as it was.

## What each engine can show

| Engine | Scope | How changes are found |
| --- | --- | --- |
| SQLite | Every table | The pre-update hook reports each row before it changes, including cascades, triggers and tables without a primary key |
| PostgreSQL | Every table | Transaction statistics name the changed tables. Row versions written by the transaction give the new rows; a second connection on the same snapshot gives the old ones. Deferred constraints and triggers run before the capture |
| MySQL, MariaDB | Target table | Rows matching your `WHERE` are read before and after the write |
| SQL Server | Target table | The same |
| DuckDB | Target table | The same. DuckDB has no triggers or cascading keys |

A partial rehearsal says so above the diff. ClickHouse, MongoDB and Redis have no rollback that fits, so the button is not offered.

## Limits

- One statement at a time. DDL, scripts and anything that may commit by itself are refused.
- Up to 10,000 changed rows.
- Commit or roll back your own open transaction first.
- PostgreSQL needs a second connection, `track_counts=on` (the default) and permission to read each changed table. Rows hidden by row-level security are reported as a warning.
- MySQL and MariaDB need InnoDB tables. A table with triggers is refused when the server also has tables that cannot roll back.
- MySQL, SQL Server and DuckDB need a primary key, and refuse an `UPDATE` that changes it.
- A rollback does not rewind sequences or auto-increment counters, and cannot undo what a trigger does outside the database, such as an HTTP call.

## How it is tested

Unit and real-server tests cover cascades, triggers, deferred triggers, cancellation, lock timeouts, drift and commits: [SQLite](../crates/drivers/sqlite/src/rehearse.rs), [PostgreSQL](../crates/drivers/postgres/tests/rehearse.rs), [MySQL](../crates/drivers/mysql/tests/rehearse.rs), [SQL Server](../crates/drivers/mssql/tests/rehearse.rs), [DuckDB](../crates/drivers/duckdb/src/rehearse.rs). CI runs them against PostgreSQL 16, MySQL 8.4 and SQL Server 2022.
