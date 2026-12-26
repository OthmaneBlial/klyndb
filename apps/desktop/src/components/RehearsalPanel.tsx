import { useState } from "react";
import { Check, Copy, RotateCcw, Square } from "lucide-react";
import {
  cellText,
  type Connection,
  type RehearsalRecord,
  type Row,
  type TableDiff,
} from "../api";
import {
  afterText,
  countRows,
  headline,
  rehearsalMarkdown,
} from "../rehearsal";

export type RehearsalState = { sql: string; connection: string } & (
  | { phase: "running" | "failed"; error?: string }
  | {
      phase: "ready" | "committing" | "committed" | "stale";
      record: RehearsalRecord;
      error?: string;
    }
);
const PAGE = 100;

function Line({
  table,
  row,
  other,
  sign,
}: {
  table: TableDiff;
  row: Row;
  other: Row | null;
  sign: "+" | "−";
}) {
  return (
    <tr className={sign === "+" ? "diff-added" : "diff-removed"}>
      <th scope="row">
        <span aria-label={sign === "+" ? "after" : "before"}>{sign}</span>
      </th>
      {row.map((cell, i) => {
        const volatile = sign === "+" && table.volatile.includes(i);
        const text = sign === "+" ? afterText(table, row, i) : cellText(cell);
        return (
          <td
            key={i}
            title={text}
            className={[
              cell.kind === "null" || volatile ? "diff-quiet" : "",
              other && cellText(other[i]) !== cellText(cell) ? "diff-cell" : "",
            ].join(" ")}
          >
            {text}
          </td>
        );
      })}
    </tr>
  );
}
function TableChanges({ table }: { table: TableDiff }) {
  const [shown, setShown] = useState(PAGE);
  const { added, changed, removed } = countRows(table);
  const label = `${table.schema}.${table.name}`;
  return (
    <section className="diff-table" aria-label={`Changes in ${label}`}>
      <h4>
        <span>{table.schema}.</span>
        {table.name}
        <small>
          {added > 0 && <b className="count-added">+{added} added</b>}
          {changed > 0 && <b className="count-changed">~{changed} changed</b>}
          {removed > 0 && <b className="count-removed">−{removed} removed</b>}
        </small>
      </h4>
      <div className="diff-scroll" tabIndex={0} role="group" aria-label={label}>
        <table>
          <thead>
            <tr>
              <th aria-label="Change" />
              {table.columns.map((name, i) => (
                <th key={i} scope="col">
                  {name}
                </th>
              ))}
            </tr>
          </thead>
          {table.rows.slice(0, shown).map(({ before, after }, i) => (
            <tbody key={i}>
              {before && (
                <Line table={table} row={before} other={after} sign="−" />
              )}
              {after && (
                <Line table={table} row={after} other={before} sign="+" />
              )}
            </tbody>
          ))}
        </table>
      </div>
      {table.rows.length > shown && (
        <button onClick={() => setShown((n) => n + PAGE * 5)}>
          Show more ({(table.rows.length - shown).toLocaleString()} left)
        </button>
      )}
    </section>
  );
}
export function RehearsalPanel({
  state,
  connection,
  connected,
  onCommit,
  onDiscard,
  onAgain,
  onCancel,
  onConnect,
}: {
  state: RehearsalState;
  connection?: Connection;
  connected: boolean;
  onCommit: () => void;
  onDiscard: () => void;
  onAgain: () => void;
  onCancel: () => void;
  onConnect: () => void;
}) {
  const [copied, setCopied] = useState("");
  if (state.phase === "running")
    return (
      <div className="result-empty" role="status">
        <span className="spinner" />
        <h3>Rehearsing the write</h3>
        <p>It runs in a transaction, every change is recorded, then undone.</p>
        <button className="danger" onClick={onCancel}>
          <Square size={13} /> Cancel
        </button>
      </div>
    );
  if (!("record" in state))
    return (
      <div className="result-empty">
        <h3>Not rehearsed</h3>
        <p className="error" role="alert">
          {state.error}
        </p>
        <button disabled={!connected} onClick={onAgain}>
          <RotateCcw size={14} /> Try again
        </button>
      </div>
    );
  const { record, phase } = state;
  const { says, really, surprising } = headline(record.sql, record.result);
  const total = record.result.tables.reduce((n, t) => n + t.rows.length, 0);
  const agent = record.origin !== "editor";
  const copy = () =>
    navigator.clipboard
      .writeText(rehearsalMarkdown(record.sql, record.result))
      .then(
        () => setCopied("Copied"),
        () => setCopied("Could not copy"),
      );
  return (
    <div className="rehearsal" data-phase={phase}>
      <header>
        <div>
          <p className="rehearsal-status" role="status">
            {phase === "committed"
              ? "Committed. The database changed exactly these rows."
              : phase === "stale"
                ? "This diff is no longer valid."
                : phase === "committing"
                  ? "Running again and comparing with this diff…"
                  : "Rolled back. Nothing has changed yet."}
          </p>
          <h3>
            {says}{" "}
            <em className={surprising ? "surprising" : ""}>
              {phase === "committed"
                ? really.replace("would change", "changed")
                : really}
            </em>
          </h3>
          {agent && (
            <p className="rehearsal-origin">
              Requested by <b>{record.origin}</b>. It cannot commit; you can.
            </p>
          )}
        </div>
        <div className="rehearsal-actions">
          <button onClick={() => void copy()} aria-live="polite">
            {copied === "Copied" ? <Check size={14} /> : <Copy size={14} />}
            {copied || "Copy for a PR"}
          </button>
          {phase !== "ready" ? (
            <button
              disabled={phase === "committing" || !connected}
              onClick={onAgain}
            >
              <RotateCcw size={14} /> Rehearse again
            </button>
          ) : (
            <>
              <button onClick={onDiscard}>Discard</button>
              {connected ? (
                <button
                  className={
                    connection?.environment === "production"
                      ? "danger"
                      : "primary"
                  }
                  onClick={onCommit}
                >
                  Commit {total.toLocaleString()}{" "}
                  {total === 1 ? "change" : "changes"}
                  {connection?.environment === "production" && " to production"}
                </button>
              ) : (
                <button className="primary" onClick={onConnect}>
                  Connect to commit
                </button>
              )}
            </>
          )}
        </div>
      </header>
      {state.error && (
        <p className="error" role="alert">
          {state.error}
        </p>
      )}
      <pre className="rehearsal-sql">{record.sql}</pre>
      {record.result.warnings.length > 0 && (
        <ul className="rehearsal-warnings">
          {record.result.warnings.map((warning) => (
            <li key={warning}>{warning}</li>
          ))}
        </ul>
      )}
      {record.result.tables.map((table) => (
        <TableChanges key={`${table.schema}.${table.name}`} table={table} />
      ))}
    </div>
  );
}
