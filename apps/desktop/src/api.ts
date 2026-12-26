import { invoke } from "@tauri-apps/api/core";
export interface Connection {
  id: string;
  name: string;
  engine: string;
  address: string;
  environment: string;
  group: string;
  color: string;
  favorite: boolean;
  read_only: boolean;
  create_file: boolean;
}
export interface Capabilities {
  key_value: boolean;
  document_queries: boolean;
  affected_rows: boolean;
  table_browse: boolean;
  routines: boolean;
  diagrams: boolean;
  transactions: boolean;
  schemas: boolean;
  explain: boolean;
  explain_analyze: boolean;
  edit_rows: boolean;
  import_rows: boolean;
  import_sql: boolean;
  cancel: boolean;
  rehearse: boolean;
  tls: boolean;
}
export interface DocumentRecord {
  json: string;
  snapshot: string | null;
}
export interface DocumentPage {
  documents: DocumentRecord[];
  has_more: boolean;
}
export interface DocumentQuery {
  database: string;
  collection: string;
  text: string;
  sort: string;
  aggregate: boolean;
  offset: number;
}
export type DocumentChange =
  | { kind: "insert"; json: string }
  | { kind: "replace"; snapshot: string; json: string }
  | { kind: "delete"; snapshot: string };
export interface Routine {
  id: string;
  schema: string;
  name: string;
  kind: string;
  arguments: string;
  returns: string | null;
  language: string;
}
export interface RoutinePage {
  routines: Routine[];
  has_more: boolean;
}
export interface Table {
  schema: string;
  name: string;
  kind: string;
}
export interface Column {
  name: string;
  data_type: string;
  nullable: boolean;
  primary_key: boolean;
  default: string | null;
  generated: boolean;
}
export interface Constraint {
  name: string;
  kind: string;
  definition: string | null;
}
export interface Trigger {
  name: string;
  definition: string;
  state: string | null;
}
export interface ForeignKey {
  name: string;
  columns: string[];
  target_schema: string;
  target_table: string;
  target_columns: (string | null)[];
}
export interface DiagramTable {
  table: Table;
  columns: Column[];
  relationships: ForeignKey[];
}
export interface Diagram {
  tables: DiagramTable[];
}
export interface TableStatistics {
  source: string;
  estimated_rows: string | null;
  table_bytes: string | null;
  index_bytes: string | null;
  total_bytes: string | null;
}
export interface TableInfo {
  editable: boolean;
  columns: Column[];
  ddl: string | null;
  indexes: Record<string, unknown>[];
  foreign_keys: Record<string, unknown>[];
  constraints: Constraint[] | null;
  triggers: Trigger[];
  statistics?: TableStatistics | null;
}
export type FilterOp =
  | "equal"
  | "not_equal"
  | "less"
  | "less_equal"
  | "greater"
  | "greater_equal"
  | "contains"
  | "like"
  | "is_null"
  | "is_not_null";
export interface TableFilter {
  column: string;
  op: FilterOp;
  value: string;
}
export interface TableQuery {
  filters: TableFilter[];
  sort: { column: string; descending: boolean }[];
  limit: number;
  offset: number;
}
export type Cell =
  | { kind: "null" }
  | { kind: "text" | "number" | "binary"; value: string }
  | { kind: "boolean"; value: boolean }
  | { kind: "json"; value: unknown };
export type Row = Cell[];
export interface TableDiff {
  schema: string;
  name: string;
  columns: string[];
  key: number[];
  volatile: number[];
  rows: { before: Row | null; after: Row | null }[];
}
export interface Rehearsal {
  reported: number;
  complete: boolean;
  warnings: string[];
  tables: TableDiff[];
}
export interface RehearsalRecord {
  id: string;
  connection: string;
  sql: string;
  origin: string;
  result: Rehearsal;
}
export type KeyValue =
  { kind: "cell"; value: Cell } | { kind: "array"; value: KeyValue[] };
export interface KeyEntry {
  key: Cell;
  data_type: string;
  ttl_ms: string;
}
export interface KeyScan {
  cursor: string;
  keys: KeyEntry[];
}
export interface KeyInspection {
  entry: KeyEntry;
  length: string;
  position: string;
  next: string | null;
  value: KeyValue;
}
export interface KeyCommandInfo {
  command: string;
  writes: boolean;
  arguments: number;
}
export type Change =
  | { kind: "insert"; values: Record<string, Cell> }
  | { kind: "update"; old: Row; values: Record<string, Cell> }
  | { kind: "delete"; old: Row };
export interface MutationResult {
  affected: number;
  pending_transaction: boolean;
}
export type ImportFormat = "csv" | "json" | "klyndb_json";
export interface ImportOptions {
  format: ImportFormat;
  delimiter: string;
  trim: boolean;
  null_value: string | null;
  empty_as_null: boolean;
}
export interface ImportPreview {
  headers: string[];
  rows: (string | null)[][];
  clipped: boolean;
}
export interface ImportSource {
  id: string;
  name: string;
  bytes: number;
  preview: ImportPreview;
}
export type ImportValueKind = "text" | "number" | "boolean" | "binary" | "json";
export interface ImportMapping {
  column: string | null;
  kind: ImportValueKind;
}
export interface ImportStatus {
  id: string;
  connection_id: string;
  done: boolean;
  read_rows: number;
  completed_statements: number;
  elapsed_ms: number;
  result: MutationResult | null;
  transaction: "idle" | "active" | "failed" | null;
  error: string | null;
}
export interface SqlSource {
  id: string;
  name: string;
  bytes: number;
  preview: {
    statements: number;
    unit: "statements" | "batches";
    sample: string[];
    warnings: string[];
  };
}
export interface ResultSet {
  columns: string[];
  rows: number;
  affected: number | null;
  truncated: boolean;
}
export interface QueryStatus {
  id: string;
  sets: ResultSet[];
  done: boolean;
  error: string | null;
  error_offset: number | null;
  elapsed_ms: number;
  connection_id: string;
  transaction: "idle" | "active" | "failed" | null;
  plan_format: PlanFormat | null;
  plan_analyze: boolean;
}
export type PlanFormat =
  | "sqlite"
  | "postgres_json"
  | "mysql_json"
  | "mysql_tree"
  | "maria_json"
  | "duck_db_json"
  | "click_house_json"
  | "sql_server_tabular";
export interface PlanNode {
  label: string;
  attributes: [string, string][];
  children: PlanNode[];
}
export interface ExecutionPlan {
  format: PlanFormat;
  raw: string;
  nodes: PlanNode[];
  warnings: string[];
}
export interface Analysis {
  statements: string[];
  warnings: string[];
  read_only: boolean;
}
export interface History {
  id: number;
  connection_id: string;
  sql: string;
  created_at: string;
  error: string | null;
  elapsed_ms: number;
}
interface Commands {
  connections: { args: undefined; result: Connection[] };
  save_connection: {
    args: {
      connection: Connection;
      password: string | null;
      remember: boolean;
      identityPassword?: string | null;
      rememberIdentity?: boolean;
      sshPassword?: string | null;
      rememberSsh?: boolean;
    };
    result: Connection;
  };
  delete_connection: { args: { id: string }; result: void };
  connect: {
    args: {
      id: string;
      password: string | null;
      identityPassword?: string | null;
      sshPassword?: string | null;
    };
    result: Capabilities;
  };
  test_connection: {
    args: {
      connection: Connection;
      password: string | null;
      identityPassword?: string | null;
      sshPassword?: string | null;
    };
    result: Capabilities;
  };
  reconnect: {
    args: {
      id: string;
      password: string | null;
      identityPassword?: string | null;
      sshPassword?: string | null;
      confirmed: boolean;
    };
    result: Capabilities;
  };
  disconnect: { args: { id: string }; result: void };
  tables: { args: { id: string }; result: Table[] };
  document_databases: { args: { id: string }; result: string[] };
  document_collections: {
    args: { id: string; database: string };
    result: Table[];
  };
  document_indexes: {
    args: { id: string; database: string; collection: string };
    result: string[];
  };
  document_query: {
    args: { id: string; query: DocumentQuery };
    result: DocumentPage;
  };
  document_change: {
    args: {
      id: string;
      database: string;
      collection: string;
      change: DocumentChange;
      confirmed: boolean;
    };
    result: { affected: number; pending_transaction: boolean };
  };
  scan_keys: {
    args: { id: string; pattern: string; cursor: string };
    result: KeyScan;
  };
  inspect_key: {
    args: { id: string; key: Cell; position: string };
    result: KeyInspection;
  };
  key_command_info: {
    args: { id: string; text: string };
    result: KeyCommandInfo;
  };
  key_command: {
    args: { id: string; text: string; confirmed: boolean };
    result: KeyValue;
  };
  routines: {
    args: { id: string; search: string; offset: number };
    result: RoutinePage;
  };
  routine_definition: {
    args: { id: string; routineId: string };
    result: string;
  };

  diagram_tables: { args: { id: string; tables: Table[] }; result: Diagram };
  export_diagram: {
    args: {
      model: Diagram;
      positions: Record<string, { x: number; y: number }>;
    };
    result: number | null;
  };
  inspect_table: { args: { id: string; table: Table }; result: TableInfo };
  table_select_sql: {
    args: { id: string; table: Table; limit: number };
    result: string;
  };
  table_query_sql: {
    args: { id: string; table: Table; query: TableQuery };
    result: string;
  };
  transaction_state: {
    args: { id: string };
    result: "idle" | "active" | "failed";
  };
  apply_changes: {
    args: { id: string; table: Table; changes: Change[]; confirmed: boolean };
    result: MutationResult;
  };
  analyze_query: { args: { sql: string; engine: string }; result: Analysis };
  start_query: {
    args: {
      connection: string;
      sql: string;
      limit: number;
      timeoutSeconds: number;
      confirmed: boolean;
    };
    result: string;
  };
  rehearse: {
    args: { connection: string; sql: string; timeoutSeconds: number };
    result: RehearsalRecord;
  };
  commit_rehearsal: {
    args: { id: string; timeoutSeconds: number };
    result: Rehearsal;
  };
  discard_rehearsal: { args: { id: string }; result: void };
  cancel_rehearsal: { args: { connection: string }; result: void };
  pending_rehearsals: { args: undefined; result: RehearsalRecord[] };
  sample_database: { args: undefined; result: Connection };
  query_status: { args: { id: string }; result: QueryStatus };
  start_plan: {
    args: {
      connection: string;
      sql: string;
      analyze: boolean;
      timeoutSeconds: number;
      confirmed: boolean;
    };
    result: string;
  };
  execution_plan: { args: { id: string }; result: ExecutionPlan };
  result_page: {
    args: { id: string; set: number; offset: number; limit: number };
    result: Row[];
  };
  cancel_query: { args: { id: string }; result: void };
  release_result: { args: { id: string }; result: void };
  load_document: { args: { id: string }; result: unknown };
  save_document: { args: { id: string; data: unknown }; result: void };
  history: { args: undefined; result: History[] };
  clear_history: { args: undefined; result: void };
  choose_ca_file: { args: undefined; result: string | null };
  choose_client_identity_file: {
    args: { engine?: string };
    result: string | null;
  };
  choose_ssh_identity_file: { args: undefined; result: string | null };
  choose_database_file: {
    args: { create: boolean; engine: string };
    result: string | null;
  };
  choose_import_file: {
    args: { options: ImportOptions };
    result: ImportSource | null;
  };
  preview_import: {
    args: { id: string; options: ImportOptions };
    result: ImportPreview;
  };
  choose_sql_import_file: {
    args: { connection: string };
    result: SqlSource | null;
  };
  start_sql_import: {
    args: {
      request: {
        source: string;
        connection: string;
        timeout_seconds: number;
        confirmed: boolean;
      };
    };
    result: string;
  };
  start_import: {
    args: {
      request: {
        source: string;
        connection: string;
        table: Table;
        options: ImportOptions;
        mapping: ImportMapping[];
        timeout_seconds: number;
        confirmed: boolean;
      };
    };
    result: string;
  };
  import_status: { args: { id: string }; result: ImportStatus };
  cancel_import: { args: { id: string }; result: void };
  release_import: { args: { id: string }; result: void };
  export_result: {
    args: { id: string; set: number; format: string; table: string };
    result: number | null;
  };
}
export function api<K extends keyof Commands>(
  command: K,
  ...args: Commands[K]["args"] extends undefined ? [] : [Commands[K]["args"]]
): Promise<Commands[K]["result"]> {
  return invoke<Commands[K]["result"]>(command, args[0]).catch(
    (error: unknown) => {
      if (
        error &&
        typeof error === "object" &&
        "message" in error &&
        typeof error.message === "string" &&
        "sql_offset" in error
      ) {
        throw new SqlError(
          error.message,
          typeof error.sql_offset === "number" ? error.sql_offset : null,
        );
      }
      throw error;
    },
  );
}
export class SqlError extends Error {
  constructor(
    message: string,
    readonly sql_offset: number | null,
  ) {
    super(message);
  }
  override toString() {
    return this.message;
  }
}
export function cellText(cell: Cell): string {
  if (cell.kind === "null") return "";
  if (cell.kind === "json") return JSON.stringify(cell.value);
  return String(cell.value);
}
