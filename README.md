<h1 align="center">Klyndb</h1>
<p align="center"><b>See what a write really does, before it commits.</b><br>A local-first database client for nine engines, built with Rust and Tauri.</p>

<p align="center">
  <a href="https://othmaneblial.github.io/klyndb/"><b>Try it in your browser</b></a> ·
  <a href="https://othmaneblial.github.io/klyndb/#film">Watch the film</a> ·
  <a href="https://github.com/OthmaneBlial/klyndb/releases/latest">Download</a> ·
  <a href="docs/REHEARSE.md">How it works</a> ·
  <a href="docs/MCP.md">Use it with agents</a>
</p>

![A DELETE reports one row. The rehearsal shows ten changed rows in five tables, then commits exactly those](docs/assets/rehearse.gif)

`DELETE FROM customers WHERE id = 3` says **1 row**. It also deletes 2 orders and 3 order items, restocks 3 products and writes an audit entry. Klyndb runs the statement in a transaction, records every changed row, rolls it back and shows you the diff. Press Commit and it runs again, but only lands if the diff is still the same.

## Install

```sh
brew install othmaneblial/tap/klyndb
```

Homebrew builds from source on your Mac, which took 17 minutes on an M2. For Windows and Linux, get the installer, `.deb` or AppImage from [Releases](https://github.com/OthmaneBlial/klyndb/releases/latest) with its SHA-256 checksum.

Then choose **Try it on a sample shop** and press **Rehearse**. No server, no password.

<details>
<summary>Build it yourself, and what is signed</summary>

You need Rust, Node 22.12+, libclang and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

```sh
git clone https://github.com/OthmaneBlial/klyndb
cd klyndb/apps/desktop
npm ci
npm run tauri dev
```

The macOS downloads are ad-hoc signed and not notarized, so macOS may refuse to open them; use Homebrew or a source build. The Windows installer is unsigned. Windows, Linux and Intel Mac packages are built and tested in CI but have not been checked by hand.

</details>

## What a rehearsal gives you

- **Every changed row**, before and after, including cascades and triggers on SQLite and PostgreSQL.
- **A commit that keeps its promise.** If the data moved since you looked, nothing is written and you see which table drifted.
- **Honest unknowns.** Clocks, sequences and random values are marked, not promised.
- **A diff for your pull request.** Copy it as Markdown:

````markdown
**DELETE says 1 row. 10 rows in 5 tables would change.**

**`main.products`** +0 ~3 −0

```diff
  id | name | price | stock
- 2 | Pour-over kettle | 59 | 12
+ 2 | Pour-over kettle | 59 | 13
```
````

| Engine | A rehearsal shows |
| --- | --- |
| SQLite, PostgreSQL | Every changed table |
| MySQL, MariaDB, SQL Server, DuckDB | The target table, labelled as partial |
| ClickHouse, MongoDB, Redis | Not available; the rest of the workspace is |

DDL, multiple statements and SQL that commits by itself are refused. [All limits](docs/REHEARSE.md#limits)

## Let an agent rehearse. Commit it yourself.

```sh
claude mcp add klyndb -- klyndb mcp
```

Any MCP client gets your schema and read-only queries, never addresses or passwords. A write becomes a rehearsal that waits in the app for you. There is no commit tool. [Set up Claude Code, Codex, Cursor and others](docs/MCP.md)

## Also in the box

SQL tabs with schema-aware completion, streamed results in a virtual grid, staged row edits, CSV/JSON/SQL import and export, execution plans, relationship diagrams, SSH tunnels, verified TLS and keychain credentials. No account and no telemetry. [Everything it does, and how it was checked](docs/FEATURES.md)

## Contributing

Start with a [good first issue](https://github.com/OthmaneBlial/klyndb/labels/good%20first%20issue) or read [CONTRIBUTING.md](CONTRIBUTING.md). The plan is in [ROADMAP.md](ROADMAP.md), and security reports go through [SECURITY.md](SECURITY.md).

If a rehearsal saves you from one bad `DELETE`, a star helps the next person find it.

[MIT](LICENSE). Third-party notices are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
