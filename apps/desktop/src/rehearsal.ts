import { cellText, type Rehearsal, type Row, type TableDiff } from "./api";

export interface Counts {
  added: number;
  changed: number;
  removed: number;
}
export function countRows(table: TableDiff): Counts {
  const counts = { added: 0, changed: 0, removed: 0 };
  for (const row of table.rows)
    counts[!row.before ? "added" : !row.after ? "removed" : "changed"]++;
  return counts;
}
const plural = (n: number, noun: string) =>
  `${n.toLocaleString("en-US")} ${noun}${n === 1 ? "" : "s"}`;
export function verb(sql: string) {
  return (
    /\b(INSERT|UPDATE|DELETE|REPLACE)\b/i.exec(sql)?.[1].toUpperCase() ??
    "The statement"
  );
}
/** "DELETE says 1 row." and "4 rows in 3 tables changed." */
export function headline(sql: string, result: Rehearsal) {
  const rows = result.tables.reduce((n, t) => n + t.rows.length, 0);
  return {
    says: `${verb(sql)} says ${plural(result.reported, "row")}.`,
    really: rows
      ? `${plural(rows, "row")} in ${plural(result.tables.length, "table")} would change.`
      : "No stored value would change.",
    surprising: rows > result.reported || result.tables.length > 1,
  };
}
export const volatileText = "(new value each run)";
export function afterText(table: TableDiff, row: Row, column: number) {
  return table.volatile.includes(column) ? volatileText : cellText(row[column]);
}
/** A diff block that GitHub colours, ready to paste into a pull request. */
export function rehearsalMarkdown(
  sql: string,
  result: Rehearsal,
  maximumRows = 50,
) {
  const { says, really } = headline(sql, result);
  const fence = (text: string) =>
    "`".repeat(
      Math.max(3, ...(text.match(/`+/g) ?? []).map((run) => run.length + 1)),
    );
  const block = (language: string, text: string) =>
    `${fence(text)}${language}\n${text}\n${fence(text)}`;
  const line = (text: string) => text.replace(/\r?\n|\r/g, "\\n");
  const parts = [
    "### Rehearsed write",
    block("sql", sql.trim()),
    `**${says} ${really}**${result.complete ? "" : " _(Target table only: partial view.)_"}`,
  ];
  for (const table of result.tables) {
    const { added, changed, removed } = countRows(table);
    const lines = [`  ${table.columns.map(line).join(" | ")}`];
    for (const { before, after } of table.rows.slice(0, maximumRows)) {
      if (before) lines.push(`- ${before.map(cellText).map(line).join(" | ")}`);
      if (after)
        lines.push(
          `+ ${after.map((_, i) => line(afterText(table, after, i))).join(" | ")}`,
        );
    }
    if (table.rows.length > maximumRows)
      lines.push(`  … ${plural(table.rows.length - maximumRows, "more row")}`);
    const name = line(`${table.schema}.${table.name}`).replace(/`/g, "'");
    parts.push(
      `**\`${name}\`** +${added} ~${changed} −${removed}`,
      block("diff", lines.join("\n")),
    );
  }
  if (result.warnings.length)
    parts.push(result.warnings.map((w) => `> ${line(w)}`).join("\n"));
  return `${parts.join("\n\n")}\n`;
}
