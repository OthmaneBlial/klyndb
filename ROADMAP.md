# Roadmap

Updated 29 December 2026. The full scope lives in [PRODUCT_SPEC.md](docs/PRODUCT_SPEC.md), evidence in [VALIDATION.md](docs/VALIDATION.md) and per-engine limits in [COMPATIBILITY.md](docs/COMPATIBILITY.md).

Klyndb is the database client that shows what a write really does before it commits. Work that makes rehearsals clearer, safer or available in more places comes first.

## Shipped in 0.2

- [x] [Rehearse](docs/REHEARSE.md): full diffs on SQLite and PostgreSQL, target-table diffs on MySQL, MariaDB, SQL Server and DuckDB; drift check on commit.
- [x] One-click sample shop.
- [x] [`klyndb mcp`](docs/MCP.md): schema and read-only queries for agents, writes as rehearsals that a person commits.
- [x] CI on macOS, Windows and Linux with real PostgreSQL, MySQL and SQL Server.
- [x] Packages for macOS arm64/x64, Windows x64 and Linux x64, and a Homebrew formula.
- [x] A [playground](https://othmaneblial.github.io/klyndb/play/) running the real interface on SQLite WASM.

## Rehearsals

- [x] Name tables that MySQL and MariaDB foreign keys may change. Verified two-level cascades, self-references and rollback on MySQL 8.4.
- [ ] Show the affected rows in those tables alongside the target diff.
- [ ] SQL Server: follow cascades, and report tables changed by triggers.
- [ ] Rehearse a short script as one transaction, with a diff per statement.
- [ ] Rehearse staged grid edits and imports through the same review.
- [ ] Filter and search inside a large diff.

## Trust and packaging

- [ ] Developer ID signing and notarization for macOS. [Blocked](https://github.com/OthmaneBlial/klyndb/issues/6): needs the owner's Apple Developer ID certificate.
- [ ] A signed Windows installer. [Blocked](https://github.com/OthmaneBlial/klyndb/issues/7): needs a code-signing certificate.
- [ ] A signed updater once those keys exist. Never weaken a system protection to work around a missing key.
- [ ] Hands-on acceptance of the Windows, Linux and Intel Mac packages.
- [ ] Windows and Linux on ARM64, RPM, and a portable Windows build.

## Everyday work

- [ ] Explorer: databases, schemas, types, sequences, users and roles where engines allow them. An unfinished PostgreSQL version is kept in [postgres-catalog.patch](docs/handoff/postgres-catalog.patch); its `CASE WHEN relkind='S'` guard still needs checking, sequence details must not advance the sequence, and roles must never expose password hashes.
- [ ] Editor: error positions for more engines, remaining dialects and completion.
- [ ] Concurrent connections: isolation of tabs, transactions, pending edits, cancellation and restoration without replaying queries.
- [ ] Structure: safe schema changes, constraints, triggers, statistics and re-creation, with explicit limits per engine.
- [ ] Grid, plans and diagrams: very large schemas and results, layout and export without losing precision.
- [ ] Settings: editor font, SQL formatting, auto-commit and driver options.
- [ ] SSH and TLS: remaining engines, proxies, multi-hop, MFA and host-key management.

## Engines

- [ ] Finish missing features and desktop acceptance for the nine current engines.
- [ ] CockroachDB, Redshift and TiDB, reusing existing protocols.
- [ ] Later, where practical: Oracle, Cassandra, ScyllaDB, Firebird, LibSQL, BigQuery, Snowflake, DynamoDB, Trino, Presto, SurrealDB, SAP HANA.
- [ ] XLSX and Parquet, backup and restore.
- [ ] Measure the cost of drivers before making them optional.

An engine counts as supported when you can connect, browse, query, edit where supported, export and disconnect. No placeholder buttons.

## Performance

- [ ] Publish measured cold and warm start, memory with 1 and 5 connections, 100,000-row results, large schemas and 100 tabs.
- [ ] Measure scrolling, IPC cost, streaming throughput and cancellation; fix what the numbers show. No invented comparisons.

## Working on it

Changes go to `main` in small validated steps. Run the focused checks for what you touched, or `./scripts/check.sh` for everything. Some Cargo target selections rebuild DuckDB's C++ library, which is slow and large, so prefer whole-workspace commands. No commercially licensed Beekeeper code, no secrets in Git, no invented benchmarks or screenshots.
