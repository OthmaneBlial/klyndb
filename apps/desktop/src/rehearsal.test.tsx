import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import type { Cell, Connection, RehearsalRecord } from "./api";
import { RehearsalPanel } from "./components/RehearsalPanel";
import { rehearsalMarkdown } from "./rehearsal";
import { restoreShortcuts } from "./shortcuts";

const n = (value: string): Cell => ({ kind: "number", value });
const t = (value: string): Cell => ({ kind: "text", value });
const record: RehearsalRecord = {
  id: "r",
  connection: "c",
  origin: "Test agent",
  sql: "DELETE FROM customers WHERE id=1",
  result: {
    reported: 1,
    complete: true,
    warnings: ["Sequences keep advancing."],
    tables: [
      {
        schema: "main",
        name: "customers",
        columns: ["id", "name"],
        key: [0],
        volatile: [],
        rows: [{ before: [n("1"), t("```\n<b>")], after: null }],
      },
      {
        schema: "main",
        name: "audit",
        columns: ["id", "event"],
        key: [0],
        volatile: [0],
        rows: [{ before: null, after: [n("77"), t("gone")] }],
      },
    ],
  },
};
test("Markdown states both counts, hides unpromised values and cannot escape its block", () => {
  const text = rehearsalMarkdown(record.sql, record.result);
  expect(text).toContain(
    "**DELETE says 1 row. 2 rows in 2 tables would change.**",
  );
  expect(text).toContain("````diff\n  id | name\n- 1 | ```\\n<b>\n````");
  expect(text).toContain("+ (new value each run) | gone");
  expect(text).not.toContain("77");
});
test("only a ready, connected rehearsal offers a commit", () => {
  const render = (
    phase: "ready" | "committed" | "stale" | "committing",
    connected = true,
    environment = "production",
  ) =>
    renderToStaticMarkup(
      <RehearsalPanel
        state={{ phase, record, sql: record.sql, connection: "c" }}
        connection={{ environment } as Connection}
        connected={connected}
        onCommit={() => {}}
        onDiscard={() => {}}
        onAgain={() => {}}
        onCancel={() => {}}
        onConnect={() => {}}
      />,
    );
  expect(render("ready")).toContain("Commit 2 changes to production");
  expect(render("ready")).toContain("Requested by <b>Test agent</b>");
  expect(render("ready", false)).toContain("Connect to commit");
  for (const phase of ["committed", "stale", "committing"] as const)
    expect(render(phase)).not.toContain("Commit 2");
});
test("a newly added default shortcut yields to an existing user binding", () => {
  const restored = restoreShortcuts({ run: "Mod-Shift-Enter" });
  expect(restored.run).toBe("Mod-Shift-Enter");
  expect(restored.rehearse).toBe("");
});
