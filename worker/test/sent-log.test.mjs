import assert from "node:assert/strict";
import { test } from "node:test";
import { readSent, recordSent } from "../.tmp-test/sent-log.js";
import { setSetting } from "../.tmp-test/settings.js";
import { testDatabase } from "./helpers/database.mjs";

function fixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  return { env: { DB }, sqlite };
}
const team = { kind: "team", id: "a" };

test("the last send is kept per person and later sends keep everyone else's", async (t) => {
  const { env, sqlite } = fixture(t);
  assert.deepEqual(await readSent(env, team, "2026-09"), {});
  await recordSent(env, team, "2026-09", ["ana", "ben"], new Date("2026-10-01T06:00:00Z"));
  await recordSent(env, team, "2026-09", ["ben"], new Date("2026-10-02T06:00:00Z"));
  assert.deepEqual(await readSent(env, team, "2026-09"), { ana: "2026-10-01T06:00:00.000Z", ben: "2026-10-02T06:00:00.000Z" });
  assert.equal(sqlite.prepare("SELECT COUNT(*) AS n FROM sent_reports").get().n, 0, "a display record never cancels a scheduled send");
});

test("teams, personal accounts and periods never share a record", async (t) => {
  const { env } = fixture(t);
  await recordSent(env, team, "2026-09", ["ana"]);
  assert.deepEqual(await readSent(env, { kind: "team", id: "b" }, "2026-09"), {});
  assert.deepEqual(await readSent(env, { kind: "personal", id: "a" }, "2026-09"), {});
  assert.deepEqual(await readSent(env, team, "2026-08"), {});
});

test("damaged records read as nothing sent", async (t) => {
  const { env } = fixture(t);
  for (const [raw, expected] of [["{", {}], ["null", {}], ["7", {}], ['{"ana":"2026-10-01T06:00:00.000Z","ben":5}', { ana: "2026-10-01T06:00:00.000Z" }]]) {
    await setSetting(env, "org:a:sent:2026-09", raw);
    assert.deepEqual(await readSent(env, team, "2026-09"), expected, raw);
  }
});

test("a storage failure after the email has gone is logged, not thrown", async (t) => {
  const log = t.mock.method(console, "error", () => {});
  await recordSent({ DB: { prepare() { throw new Error("unavailable"); } } }, team, "2026-09", ["ana"]);
  assert.equal(log.mock.callCount(), 1);
});
