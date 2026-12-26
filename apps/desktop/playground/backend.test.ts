import { expect, test } from "vitest";
import type { Rehearsal, RehearsalRecord } from "../src/api";
import { invoke } from "./backend";

const count = async (table: string) => {
  const sql = `SELECT count(*) FROM ${table}`;
  const id = await invoke<string>("start_query", { sql, limit: 1 });
  return JSON.stringify(
    await invoke("result_page", { id, set: 0, offset: 0, limit: 1 }),
  );
};
const rehearse = (sql: string) => invoke<RehearsalRecord>("rehearse", { sql });

test("the playground captures cascades and triggers, rolls back and refuses drift", async () => {
  const before = await count("customers");
  const { id, result } = await rehearse("DELETE FROM customers WHERE id = 3;");
  expect(result.reported).toBe(1);
  // The same numbers the desktop core asserts for this sample.
  expect(
    Object.fromEntries(result.tables.map((t) => [t.name, t.rows.length])),
  ).toEqual({
    customers: 1,
    orders: 2,
    order_items: 3,
    products: 3,
    audit_log: 1,
  });
  expect(await count("customers")).toBe(before);

  await invoke("start_query", {
    sql: "UPDATE customers SET city='Nice' WHERE id=3",
    limit: 1,
  });
  await expect(invoke("commit_rehearsal", { id })).rejects.toMatch(
    "Not committed",
  );
  expect(await count("customers")).toBe(before);
  const fresh = await rehearse("DELETE FROM customers WHERE id = 3");
  const done = await invoke<Rehearsal>("commit_rehearsal", { id: fresh.id });
  expect(done.reported).toBe(1);
  expect(await count("customers")).not.toBe(before);
  await expect(rehearse("DELETE FROM orders; COMMIT")).rejects.toMatch("one");
}, 10_000);
