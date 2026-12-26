import init from "@sqlite.org/sqlite-wasm";
import shop from "../../../crates/core/src/sample.sql?raw";
import type {
  Capabilities,
  Cell,
  Change,
  Column,
  Connection,
  QueryStatus,
  Rehearsal,
  RehearsalRecord,
  Row,
  Table,
  TableDiff,
  TableInfo,
  TableQuery,
} from "../src/api";

/**
 * Stands in for the Rust core on the website: the same capture as
 * crates/drivers/sqlite/src/rehearse.rs, on SQLite compiled to WebAssembly.
 */
const ID = "sample";
const connection: Connection = {
  id: ID,
  name: "Sample shop",
  engine: "sqlite",
  address: "sample-shop.db (in this tab)",
  environment: "development",
  group: "",
  color: "",
  favorite: false,
  read_only: false,
  create_file: false,
};
const capabilities: Capabilities = {
  key_value: false,
  document_queries: false,
  affected_rows: true,
  table_browse: true,
  routines: false,
  diagrams: false,
  transactions: true,
  schemas: false,
  explain: false,
  explain_analyze: false,
  edit_rows: true,
  import_rows: false,
  import_sql: false,
  cancel: true,
  rehearse: true,
  tls: false,
};
const opened = init().then((sqlite3) => {
  const db = new sqlite3.oo1.DB(":memory:");
  db.exec("PRAGMA foreign_keys=ON");
  db.exec(shop);
  return { capi: sqlite3.capi, db };
});
type Opened = Awaited<typeof opened>;

const quote = (name: string) => `"${name.replaceAll('"', '""')}"`;
const literal = (text: string) => `'${text.replaceAll("'", "''")}'`;
function cell(value: unknown): Cell {
  if (value === null || value === undefined) return { kind: "null" };
  if (typeof value === "number" || typeof value === "bigint")
    return { kind: "number", value: String(value) };
  if (value instanceof Uint8Array)
    return {
      kind: "binary",
      value: [...value].map((b) => b.toString(16).padStart(2, "0")).join(""),
    };
  return { kind: "text", value: String(value) };
}
/** Lets a rerun of the page's own SQL see comments and strings as blanks. */
const code = (sql: string) =>
  sql.replace(/--[^\n]*|\/\*[\s\S]*?\*\/|'(?:[^']|'')*'|"(?:[^"]|"")*"/g, " ");

function select({ db }: Opened, sql: string, limit = Infinity) {
  const columns: string[] = [];
  const rows: Row[] = [];
  const statement = db.prepare(sql);
  try {
    if (statement.columnCount) columns.push(...statement.getColumnNames());
    while (statement.step() && rows.length < limit)
      if (columns.length)
        rows.push(columns.map((_, i) => cell(statement.get(i))));
  } finally {
    statement.finalize();
  }
  return { columns, rows };
}
function columnsOf(open: Opened, table: string): Column[] {
  return select(
    open,
    `SELECT name,type,"notnull",dflt_value,pk,hidden FROM pragma_table_xinfo(${literal(table)}) WHERE hidden IN (0,3) ORDER BY cid`,
  ).rows.map((row) => {
    const [name, type, required, preset, key, hidden] = row.map((c) =>
      c.kind === "null" ? null : String(c.value),
    );
    return {
      name: name!,
      data_type: type ?? "",
      nullable: required === "0",
      primary_key: key !== "0",
      default: preset,
      generated: hidden !== "0",
    };
  });
}

interface Event {
  table: string;
  old: Row | null;
  new: Row | null;
  from: string;
  to: string;
}
function netChanges(open: Opened, events: Event[]): TableDiff[] {
  const names = [...new Set(events.map((e) => e.table))];
  return names
    .map((name) => {
      const rows: TableDiff["rows"] = [];
      const index = new Map<string, number>();
      for (const event of events.filter((e) => e.table === name)) {
        let entry = index.get(event.old ? event.from : event.to);
        if (entry === undefined)
          entry = rows.push({ before: event.old, after: null }) - 1;
        if (event.old && event.new) index.delete(event.from);
        index.set(event.new ? event.to : event.from, entry);
        rows[entry].after = event.new;
      }
      const columns = columnsOf(open, name);
      return {
        schema: "main",
        name,
        columns: columns.map((c) => c.name),
        key: columns.flatMap((c, i) => (c.primary_key ? [i] : [])),
        volatile: [] as number[],
        rows: rows.filter(
          (r) => JSON.stringify(r.before) !== JSON.stringify(r.after),
        ),
      };
    })
    .filter((t) => t.rows.length > 0);
}
/** Runs inside a new transaction, which stays open when this succeeds. */
function attempt(open: Opened, sql: string): Rehearsal {
  const { capi, db } = open;
  db.exec("BEGIN IMMEDIATE");
  const events: Event[] = [];
  const read = (get: (db: never, i: number) => unknown): Row =>
    Array.from({ length: capi.sqlite3_preupdate_count(db) }, (_, i) =>
      cell(get(db as never, i)),
    );
  // The published types omit the hook's last argument.
  const hook = capi.sqlite3_preupdate_hook as unknown as (
    db: unknown,
    callback: unknown,
    context: number,
  ) => void;
  hook(
    db,
    (
      _context: unknown,
      _db: unknown,
      op: number,
      _schema: unknown,
      table: string,
      from: bigint,
      to: bigint,
    ) => {
      if (table.startsWith("sqlite_")) return;
      const inserts = op === capi.SQLITE_INSERT;
      const deletes = op === capi.SQLITE_DELETE;
      events.push({
        table,
        old: inserts ? null : read(capi.sqlite3_preupdate_old_js as never),
        new: deletes ? null : read(capi.sqlite3_preupdate_new_js as never),
        from: String(from),
        to: String(inserts ? from : to),
      });
    },
    0,
  );
  try {
    select(open, sql);
  } finally {
    hook(db, 0, 0);
  }
  const reported = Number(db.changes());
  const tables = netChanges(open, events);
  return { reported, complete: true, warnings: [], tables };
}
function rollback({ capi, db }: Opened) {
  if (!capi.sqlite3_get_autocommit(db)) db.exec("ROLLBACK");
}
function drift(approved: Rehearsal, fresh: Rehearsal) {
  if (approved.reported !== fresh.reported)
    return `the statement now changes ${fresh.reported} rows instead of ${approved.reported}`;
  const masked = (table: TableDiff, volatile: number[]) =>
    JSON.stringify(
      table.rows.map(({ before, after }) => [
        before,
        after?.map((c, i) => (volatile.includes(i) ? null : c)) ?? null,
      ]),
    );
  for (const table of approved.tables) {
    const now = fresh.tables.find((t) => t.name === table.name);
    if (!now) return `${table.name} is no longer changed`;
    if (masked(now, table.volatile) !== masked(table, table.volatile))
      return `rows in ${table.name} differ from the approved diff`;
  }
  return fresh.tables.length === approved.tables.length
    ? null
    : "another table is now changed";
}
function rehearsable(sql: string) {
  const text = code(sql).trim().replace(/;\s*$/, "");
  if (
    text.includes(";") ||
    !/^(INSERT|UPDATE|DELETE|REPLACE|WITH)\b/i.test(text)
  )
    throw "Rehearse runs one INSERT, UPDATE or DELETE statement. Other SQL may commit implicitly or cannot be rolled back safely.";
}
function idle({ capi, db }: Opened) {
  if (!capi.sqlite3_get_autocommit(db))
    throw "Commit or roll back the open transaction before rehearsing";
}
async function rehearse(open: Opened, sql: string): Promise<Rehearsal> {
  rehearsable(sql);
  idle(open);
  try {
    const first = attempt(open, sql);
    rollback(open);
    // A second run shows which values, such as clocks, differ every time.
    if (first.tables.some((t) => t.rows.some((r) => r.after))) {
      const year = String(new Date().getUTCFullYear());
      if (
        JSON.stringify(
          first.tables.map((t) => t.rows.map((r) => r.after)),
        ).includes(`"${year}-`)
      )
        await new Promise((done) => setTimeout(done, 1100));
      idle(open);
      const second = attempt(open, sql);
      for (const table of first.tables) {
        const other = second.tables.find((t) => t.name === table.name);
        table.volatile = table.columns.flatMap((_, i) =>
          table.rows.some(
            (r, n) =>
              JSON.stringify(r.after?.[i]) !==
              JSON.stringify(other?.rows[n]?.after?.[i]),
          )
            ? [i]
            : [],
        );
      }
      const reason = drift(first, second);
      if (reason)
        throw `Two rehearsals disagreed: ${reason}. The data is changing or the statement is random. Nothing was changed; try again.`;
    }
    return first;
  } finally {
    rollback(open);
  }
}

function tableSql(columns: Column[], table: Table, query: TableQuery) {
  const operators: Record<string, string> = {
    equal: "=",
    not_equal: "<>",
    less: "<",
    less_equal: "<=",
    greater: ">",
    greater_equal: ">=",
    like: "LIKE",
  };
  const where = query.filters.map(({ column, op, value }) => {
    const name = quote(column);
    if (op === "is_null") return `${name} IS NULL`;
    if (op === "is_not_null") return `${name} IS NOT NULL`;
    if (op === "contains") return `instr(${name},${literal(value)})>0`;
    const number = value.trim() !== "" && Number.isFinite(Number(value));
    return `${name} ${operators[op]} ${number ? value : literal(value)}`;
  });
  const order = query.sort.map(
    (s) => `${quote(s.column)} ${s.descending ? "DESC" : "ASC"}`,
  );
  for (const c of columns)
    if (c.primary_key && !query.sort.some((s) => s.column === c.name))
      order.push(`${quote(c.name)} ASC`);
  return `SELECT * FROM ${quote(table.schema)}.${quote(table.name)}${where.length ? ` WHERE ${where.join(" AND ")}` : ""}${order.length ? ` ORDER BY ${order.join(", ")}` : ""} LIMIT ${query.limit} OFFSET ${query.offset};`;
}
function inspect(open: Opened, table: Table): TableInfo {
  const text = (sql: string) =>
    select(open, sql).rows.map((r) =>
      r.map((c) => (c.kind === "null" ? "" : String(c.value))),
    );
  const name = literal(table.name);
  return {
    editable: table.kind === "table",
    columns: columnsOf(open, table.name),
    ddl:
      text(`SELECT sql FROM sqlite_schema WHERE name=${name}`)[0]?.[0] ?? null,
    indexes: text(`SELECT name,"unique" FROM pragma_index_list(${name})`).map(
      ([index, unique]) => ({ name: index, unique: unique === "1" }),
    ),
    foreign_keys: text(
      `SELECT "from","table","to",on_delete FROM pragma_foreign_key_list(${name})`,
    ).map(([from, target, to, on_delete]) => ({
      from,
      table: target,
      to,
      on_delete,
    })),
    constraints: null,
    triggers: text(
      `SELECT name,sql FROM sqlite_schema WHERE type='trigger' AND tbl_name=${name}`,
    ).map(([trigger, definition]) => ({
      name: trigger,
      definition,
    })) as unknown as TableInfo["triggers"],
  };
}
function applyChanges(open: Opened, table: Table, changes: Change[]) {
  const value = (c: Cell) =>
    c.kind === "null"
      ? "NULL"
      : c.kind === "number"
        ? c.value
        : c.kind === "binary"
          ? `x'${c.value}'`
          : literal(String(c.value));
  const columns = columnsOf(open, table.name);
  const name = `${quote(table.schema)}.${quote(table.name)}`;
  const same = (old: Row) =>
    columns.map((c, i) => `${quote(c.name)} IS ${value(old[i])}`).join(" AND ");
  open.db.exec("SAVEPOINT edits");
  try {
    for (const change of changes) {
      const pairs =
        change.kind === "delete" ? [] : Object.entries(change.values);
      open.db.exec(
        change.kind === "insert"
          ? `INSERT INTO ${name}(${pairs.map(([k]) => quote(k)).join(",")}) VALUES(${pairs.map(([, v]) => value(v)).join(",")})`
          : change.kind === "update"
            ? `UPDATE ${name} SET ${pairs.map(([k, v]) => `${quote(k)}=${value(v)}`).join(",")} WHERE ${same(change.old)}`
            : `DELETE FROM ${name} WHERE ${same(change.old)}`,
      );
      if (Number(open.db.changes()) !== 1)
        throw "The row changed since it was loaded. Refresh and try again.";
    }
    open.db.exec("RELEASE edits");
  } catch (error) {
    open.db.exec("ROLLBACK TO edits; RELEASE edits");
    throw error;
  }
  return {
    affected: changes.length,
    pending_transaction: !open.capi.sqlite3_get_autocommit(open.db),
  };
}

let next = 0;
const results = new Map<string, { status: QueryStatus; rows: Row[][] }>();
const rehearsals = new Map<string, RehearsalRecord>();
const transaction = ({ capi, db }: Opened) =>
  capi.sqlite3_get_autocommit(db) ? "idle" : "active";
function run(open: Opened, sql: string, limit: number) {
  const id = `result-${++next}`;
  const started = performance.now();
  const status: QueryStatus = {
    id,
    sets: [],
    done: true,
    error: null,
    error_offset: null,
    elapsed_ms: 0,
    connection_id: ID,
    transaction: "idle",
    plan_format: null,
    plan_analyze: false,
  };
  const rows: Row[][] = [];
  try {
    // Statement boundaries come from the SQLite tokenizer itself.
    let rest = sql;
    while (code(rest).trim()) {
      let end = rest.indexOf(";") + 1;
      while (end && !open.capi.sqlite3_complete(rest.slice(0, end)))
        end = rest.indexOf(";", end) + 1;
      const one = end ? rest.slice(0, end) : rest;
      rest = end ? rest.slice(end) : "";
      if (!code(one).replace(/;/g, "").trim()) continue;
      const before = open.db.changes(true);
      const set = select(open, one, limit + 1);
      status.sets.push({
        columns: set.columns,
        rows: Math.min(set.rows.length, limit),
        affected: set.columns.length
          ? null
          : Number(open.db.changes(true)) - Number(before),
        truncated: set.rows.length > limit,
      });
      rows.push(set.rows.slice(0, limit));
    }
  } catch (error) {
    status.error = error instanceof Error ? error.message : String(error);
  }
  status.elapsed_ms = Math.round(performance.now() - started);
  status.transaction = transaction(open);
  results.set(id, { status, rows });
  return id;
}

/* eslint-disable @typescript-eslint/no-explicit-any -- one untyped IPC boundary, as in Tauri. */
const commands: Record<string, (args: any, open: Opened) => unknown> = {
  connections: () => [],
  sample_database: () => connection,
  connect: () => capabilities,
  reconnect: () => capabilities,
  disconnect: () => undefined,
  tables: (_, open) =>
    select(
      open,
      "SELECT type,name FROM sqlite_schema WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY name",
    ).rows.map(([kind, name]) => ({
      schema: "main",
      name: (name as { value: string }).value,
      kind: (kind as { value: string }).value,
    })),
  inspect_table: ({ table }, open) => inspect(open, table),
  table_select_sql: ({ table, limit }) =>
    `SELECT * FROM ${quote(table.schema)}.${quote(table.name)} LIMIT ${limit};`,
  table_query_sql: ({ table, query }, open) =>
    tableSql(columnsOf(open, table.name), table, query),
  transaction_state: (_, open) => transaction(open),
  apply_changes: ({ table, changes }, open) =>
    applyChanges(open, table, changes),
  analyze_query: ({ sql }) => {
    const text = code(sql);
    const writes =
      /\b(INSERT|UPDATE|DELETE|REPLACE|DROP|ALTER|CREATE|ATTACH|VACUUM)\b/i.exec(
        text,
      )?.[1];
    return {
      statements: [sql],
      warnings: writes
        ? [`${writes.toUpperCase()} changes the sample database in this tab.`]
        : [],
      read_only: !writes,
    };
  },
  start_query: ({ sql, limit }, open) => run(open, sql, limit),
  query_status: ({ id }) => results.get(id)?.status,
  result_page: ({ id, set, offset, limit }) =>
    results.get(id)?.rows[set]?.slice(offset, offset + limit) ?? [],
  release_result: ({ id }) => void results.delete(id),
  cancel_query: () => undefined,
  rehearse: async ({ sql }, open) => {
    const result = await rehearse(open, sql);
    const id = `rehearsal-${++next}`;
    const record = { id, connection: ID, sql, origin: "editor", result };
    rehearsals.set(id, record);
    return record;
  },
  commit_rehearsal: ({ id }, open) => {
    const record = rehearsals.get(id);
    if (!record) throw "This rehearsal is no longer available. Rehearse again.";
    idle(open);
    try {
      const fresh = attempt(open, record.sql);
      const reason = drift(record.result, fresh);
      if (reason)
        throw `Not committed: ${reason}. Nothing was changed. Rehearse again to review the new result.`;
      open.db.exec("COMMIT");
      rehearsals.delete(id);
      return fresh;
    } finally {
      rollback(open);
    }
  },
  discard_rehearsal: ({ id }) => void rehearsals.delete(id),
  cancel_rehearsal: () => undefined,
  pending_rehearsals: () => [],
  load_document: () => null,
  save_document: () => undefined,
  history: () => [],
  clear_history: () => undefined,
};
/* eslint-enable @typescript-eslint/no-explicit-any */

export async function invoke<T>(command: string, args?: unknown): Promise<T> {
  const run = commands[command];
  if (!run)
    throw "This part needs the desktop app. The playground is SQLite in your browser tab.";
  try {
    return (await run(args ?? {}, await opened)) as T;
  } catch (error) {
    throw error instanceof Error ? error.message : error;
  }
}
