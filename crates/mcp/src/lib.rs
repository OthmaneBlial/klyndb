//! `klyndb mcp`: database access for agents over newline-delimited JSON-RPC.
//! Reads use read-only sessions. Writes are only rehearsed: they are rolled back
//! and wait in the app, where a person reviews the row diff. There is no commit tool.
use klyndb_connections::{Connection, Store};
use klyndb_core::Engine;
use klyndb_driver_api::{Cell, Error, Result, Row, Table, rehearse::Rehearsal};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_REQUEST: u64 = 8 * 1024 * 1024;
const TIMEOUT: u64 = 60;
const INSTRUCTIONS: &str = "Klyndb gives you schemas and read-only queries on the user's saved databases. You cannot change data. Call rehearse_write with one INSERT, UPDATE or DELETE: it runs in a transaction, records every changed row, and is always rolled back. The user then reviews that diff in the Klyndb app and is the only one who can commit it. After rehearsing, tell the user what would change and ask them to review it in Klyndb.";

pub struct Server {
    reader: Engine,
    writer: Engine,
    allowed: Vec<String>,
    client: String,
}
fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "annotations": {"readOnlyHint": name != "rehearse_write", "destructiveHint": false, "openWorldHint": false},
    })
}
fn tools() -> Value {
    let connection =
        json!({"type":"string","description":"Connection name or id from list_connections"});
    json!([
        tool(
            "list_connections",
            "List the databases saved in Klyndb: names, engines and environments. Never addresses or credentials.",
            json!({}),
            &[]
        ),
        tool(
            "list_tables",
            "List tables and views of one connection.",
            json!({"connection":connection}),
            &["connection"]
        ),
        tool(
            "describe_table",
            "Show columns, keys, indexes and triggers of one table.",
            json!({"connection":connection,"schema":{"type":"string"},"table":{"type":"string"}}),
            &["connection", "schema", "table"]
        ),
        tool(
            "query",
            "Run one read-only SELECT. Writes are refused; use rehearse_write for them.",
            json!({"connection":connection,"sql":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":1000,"default":100}}),
            &["connection", "sql"]
        ),
        tool(
            "rehearse_write",
            "Rehearse one INSERT, UPDATE or DELETE. It is executed, every changed row is recorded (including cascades and triggers on SQLite and PostgreSQL), then it is rolled back. The diff waits in Klyndb for the user to commit or discard.",
            json!({"connection":connection,"sql":{"type":"string"}}),
            &["connection", "sql"]
        ),
    ])
}
fn text<'a>(arguments: &'a Value, name: &str) -> Result<&'a str> {
    arguments[name]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| Error::new(format!("Missing text argument: {name}")))
}
fn plain(cell: &Cell) -> Value {
    match cell {
        Cell::Null => Value::Null,
        Cell::Boolean(v) => json!(v),
        Cell::Json(v) => v.clone(),
        // Text keeps every digit of large integers and decimals.
        Cell::Text(v) | Cell::Number(v) | Cell::Binary(v) => json!(v),
    }
}
fn cells(row: &Row) -> Vec<Value> {
    row.iter().map(plain).collect()
}
fn summary(result: &Rehearsal) -> Value {
    const SAMPLE: usize = 20;
    json!({
        "database_reports_rows": result.reported,
        "rows_that_would_change": result.tables.iter().map(|t| t.rows.len()).sum::<usize>(),
        "includes_cascades_and_triggers": result.complete,
        "warnings": result.warnings,
        "tables": result.tables.iter().map(|t| json!({
            "table": format!("{}.{}", t.schema, t.name),
            "columns": t.columns,
            "changed_rows": t.rows.len(),
            "first_rows": t.rows.iter().take(SAMPLE).map(|r| json!({
                "before": r.before.as_ref().map(cells),
                "after": r.after.as_ref().map(cells),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}
impl Server {
    /// `allowed` limits access to the named connections; empty means all of them.
    pub fn open(state: &Path, allowed: Vec<String>) -> Result<Self> {
        let server = Self {
            reader: Engine::new(Store::open(state)?).read_only(),
            writer: Engine::new(Store::open(state)?),
            allowed,
            client: "an agent".into(),
        };
        for name in &server.allowed {
            server.find(name)?;
        }
        Ok(server)
    }
    fn connections(&self) -> Result<Vec<Connection>> {
        let mut saved = self.reader.store.connections()?;
        saved.retain(|c| {
            self.allowed.is_empty() || self.allowed.iter().any(|a| *a == c.name || *a == c.id)
        });
        Ok(saved)
    }
    fn find(&self, name: &str) -> Result<Connection> {
        let mut found = self.connections()?;
        found.retain(|c| c.name == name || c.id == name);
        match found.len() {
            1 => Ok(found.remove(0)),
            0 => Err(Error::new(
                "Unknown connection. Call list_connections for the available names.",
            )),
            _ => Err(Error::new(
                "Several connections have this name. Use the id from list_connections.",
            )),
        }
    }
    async fn call(&self, name: &str, arguments: &Value) -> Result<Value> {
        if name == "list_connections" {
            let list = self.connections()?.into_iter().map(|c| {
                json!({"id":c.id,"name":c.name,"engine":c.engine,"environment":c.environment,
                    "writes": if c.read_only { "never: this connection is read-only" } else { "rehearsal only" }})
            });
            return Ok(json!({"connections": list.collect::<Vec<_>>()}));
        }
        let config = self.find(text(arguments, "connection")?)?;
        if ["mongodb", "redis"].contains(&config.engine.as_str()) {
            return Err(Error::new(
                "The MCP server supports SQL databases; MongoDB and Redis are available in the app only",
            ));
        }
        let engine = if name == "rehearse_write" {
            &self.writer
        } else {
            &self.reader
        };
        // Sessions last one call: no idle connection, and no lock on local files.
        engine
            .connect(&config.id, None, None, None)
            .await
            .map_err(|e| {
                Error::new(format!(
                    "{} If this database needs a password, save it in the Klyndb app first.",
                    e.message
                ))
            })?;
        let result = self.connected(engine, &config, name, arguments).await;
        let _ = engine.disconnect(&config.id).await;
        result
    }
    async fn connected(
        &self,
        engine: &Engine,
        config: &Connection,
        name: &str,
        arguments: &Value,
    ) -> Result<Value> {
        let id = &config.id;
        let bounded = Duration::from_secs(TIMEOUT);
        let late = |_| Error::new("The database did not answer in time");
        match name {
            "list_tables" => {
                let driver = engine.driver(id).await?;
                let tables = tokio::time::timeout(bounded, driver.tables())
                    .await
                    .map_err(late)??;
                Ok(json!({"tables": tables}))
            }
            "describe_table" => {
                let table = Table {
                    schema: text(arguments, "schema")?.into(),
                    name: text(arguments, "table")?.into(),
                    kind: "table".into(),
                };
                let driver = engine.driver(id).await?;
                let info = tokio::time::timeout(bounded, driver.inspect(&table))
                    .await
                    .map_err(late)??;
                if info.columns.is_empty() {
                    return Err(Error::new("Table not found"));
                }
                Ok(json!(info))
            }
            "query" => {
                let limit = arguments["limit"].as_u64().unwrap_or(100).clamp(1, 1000) as usize;
                let sql = text(arguments, "sql")?;
                let job = engine
                    .start(id.clone(), sql.into(), limit, TIMEOUT, false)
                    .await?;
                let result = self.rows(engine, &job, limit).await;
                engine.release(&job)?;
                result
            }
            "rehearse_write" => {
                let record = engine
                    .rehearse(id, text(arguments, "sql")?, &self.client, TIMEOUT)
                    .await?;
                Ok(json!({
                    "committed": false,
                    "status": "Rolled back. Waiting for the user to review it in the Klyndb app; only they can commit it.",
                    "rehearsal": record.id,
                    "diff": summary(&record.result),
                }))
            }
            _ => Err(Error::new("Unknown tool")),
        }
    }
    async fn rows(&self, engine: &Engine, id: &str, limit: usize) -> Result<Value> {
        let job = engine.job(id)?;
        let status = loop {
            let status = job.status()?;
            if status.done {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        };
        if let Some(message) = status.error {
            return Err(Error::new(message));
        }
        let set = status
            .sets
            .first()
            .ok_or_else(|| Error::new("The query returned no result"))?;
        let rows = job.page(0, 0, limit)?;
        Ok(json!({
            "columns": set.columns,
            "rows": rows.iter().map(cells).collect::<Vec<_>>(),
            "truncated": set.truncated,
        }))
    }
    /// Answer one message; notifications have no answer.
    pub async fn handle(&mut self, message: &Value) -> Option<Value> {
        let id = message.get("id").filter(|id| !id.is_null())?;
        let params = &message["params"];
        let reply = match message["method"].as_str() {
            Some("initialize") => {
                if let Some(name) = params["clientInfo"]["name"].as_str() {
                    let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
                    // The app reserves this origin for a person's own rehearsals.
                    if !name.trim().is_empty() && name != klyndb_core::rehearsal::EDITOR {
                        self.client = name;
                    }
                }
                let asked = params["protocolVersion"].as_str().unwrap_or_default();
                let version = VERSIONS.into_iter().find(|v| *v == asked);
                Ok(json!({
                    "protocolVersion": version.unwrap_or(VERSIONS[0]),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "klyndb", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS,
                }))
            }
            Some("ping") => Ok(json!({})),
            Some("tools/list") => Ok(json!({"tools": tools()})),
            Some("tools/call") => {
                let name = params["name"].as_str().unwrap_or_default();
                let (value, failed) = match self.call(name, &params["arguments"]).await {
                    Ok(value) => (value.to_string(), false),
                    Err(error) => (error.message, true),
                };
                Ok(json!({"content":[{"type":"text","text":value}],"isError":failed}))
            }
            Some(_) => Err((-32601, "Method not found")),
            None => Err((-32600, "Invalid request")),
        };
        Some(match reply {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err((code, text)) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":text}})
            }
        })
    }
}
/// Serve until the client closes its end.
pub async fn serve(
    mut server: Server,
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> std::io::Result<()> {
    let mut input = BufReader::new(input);
    loop {
        let mut line = vec![];
        let read = (&mut input)
            .take(MAX_REQUEST)
            .read_until(b'\n', &mut line)
            .await?;
        if read == 0 {
            return Ok(());
        }
        if read as u64 == MAX_REQUEST {
            return Err(std::io::Error::other("MCP request exceeds 8 MiB"));
        }
        if line.trim_ascii().is_empty() {
            continue;
        }
        let answer = match serde_json::from_slice(&line) {
            Ok(message) => server.handle(&message).await,
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if let Some(answer) = answer {
            output.write_all(format!("{answer}\n").as_bytes()).await?;
            output.flush().await?;
        }
    }
}
