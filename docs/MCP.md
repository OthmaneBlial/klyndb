# Klyndb for agents

`klyndb mcp` is a Model Context Protocol server over standard input and output. It uses the connections you saved in the app.

| Tool | What it does |
| --- | --- |
| `list_connections` | Names, engines and environments. Never addresses or credentials |
| `list_tables`, `describe_table` | Tables, columns, keys, indexes and triggers |
| `query` | One statement in a read-only session, up to 1,000 rows |
| `rehearse_write` | Runs one `INSERT`, `UPDATE` or `DELETE`, records the changed rows and rolls back |

There is no commit tool. A rehearsal waits in the app under **Review**, where you read the diff and commit or discard it. It expires after 24 hours. Committing re-runs the statement and stops if the result drifted. See [REHEARSE.md](REHEARSE.md).

## Set it up

Homebrew and the Linux packages put `klyndb` on your `PATH`. Otherwise use the full path:

- macOS: `/Applications/Klyndb.app/Contents/MacOS/klyndb`
- Windows: `%LOCALAPPDATA%\Klyndb\klyndb.exe`

Claude Code:

```sh
claude mcp add klyndb -- klyndb mcp
```

Codex:

```sh
codex mcp add klyndb -- klyndb mcp
```

Cursor and other clients that read JSON:

```json
{ "mcpServers": { "klyndb": { "command": "klyndb", "args": ["mcp"] } } }
```

Offer only some connections by repeating `--connection`:

```sh
klyndb mcp --connection "Staging" --connection "Sample shop"
```

## Good to know

- Query results and rehearsed rows go to your agent, and so to its model provider. Limit the server to connections whose data may leave your machine.
- A database that needs a password must have it saved in the system keychain from the app.
- Connections marked read-only refuse rehearsals.
- MongoDB and Redis are available in the app only.
- The read-only session is enforced by Klyndb and by the database where the engine supports it. For production, also connect with a database user that has only the rights you want an agent to have.
