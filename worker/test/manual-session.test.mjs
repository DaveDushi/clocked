import assert from "node:assert/strict";
import { test } from "node:test";
import { handleManualSession } from "../.tmp-test/manual-session.js";
import { testDatabase } from "./helpers/database.mjs";

function fixture(t, timezone = "UTC") {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  t.mock.timers.enable({ apis: ["Date"], now: Date.parse("2026-10-22T12:00:00Z") });
  sqlite.exec(`INSERT INTO user (id,name,email,emailVerified,createdAt,updatedAt) VALUES ('ana','Ana','ana@example.test',1,1,1);
    INSERT INTO sessions (id,user_id,start_utc,end_utc) VALUES ('recorded-1','ana','2026-10-22T08:00:00.000Z','2026-10-22T09:00:00.000Z');`);
  const env = { DB, REPORT_TZ: "UTC" };
  const announcements = [];
  const save = async (method, body, actor = "ana") => {
    const request = new Request("https://clocked.test/api/manual-session", { method, body: JSON.stringify(body) });
    const response = await handleManualSession(request, new URL(request.url), env, "ana", actor, timezone, { kind: "personal" },
      (...args) => announcements.push(args));
    return { status: response.status, body: await response.json() };
  };
  const rows = () => sqlite.prepare("SELECT id, start_utc, end_utc FROM sessions ORDER BY start_utc").all().map((row) => ({ ...row }));
  return { save, rows, sqlite, DB, announcements };
}

test("two edits that read the same recording can only replace it once", async t => {
  const { DB, sqlite, save, announcements } = fixture(t);
  const { batch } = DB;
  // D1 serializes batches. Queue them on the test helper's single SQLite connection.
  let queue = Promise.resolve();
  const batches = t.mock.method(DB, "batch", statements => {
    queue = queue.then(() => batch(statements));
    return queue;
  });
  const entry = { id: "recorded-1", date: "2026-10-22", start: "08:00" };
  const results = await Promise.all(["09:30", "10:00"].map(end => save("PATCH", { ...entry, end })));
  assert.equal(batches.mock.callCount(), 2);
  assert.deepEqual(results.map(r => r.status).sort(), [200, 404]);
  assert.deepEqual(results.find(r => r.status === 404).body, { error: "not found" });
  assert.equal(announcements.length, 1);
  const winner = results.find(r => r.status === 200).body.id;
  assert.deepEqual(sqlite.prepare("SELECT id,replaces_id FROM sessions").all().map(r => [r.id, r.replaces_id]), [[winner, entry.id]]);
  assert.equal(sqlite.prepare("SELECT id FROM session_deletions").get().id, entry.id);
  const next = await save("PATCH", { ...entry, id: winner, end: "11:00" });
  assert.equal(next.status, 200);
  assert.equal(sqlite.prepare("SELECT replaces_id FROM sessions").get().replaces_id, entry.id);
});

for (const method of ["DELETE", "PATCH"]) {
  test(`${method} rolls back when the tombstone cannot be saved`, async t => {
    const { sqlite, save, rows, announcements } = fixture(t);
    const before = rows();
    sqlite.exec("CREATE TRIGGER fail BEFORE INSERT ON session_deletions BEGIN SELECT RAISE(ABORT,'tombstone unavailable'); END");
    await assert.rejects(save(method, { id: "recorded-1", date: "2026-10-22", start: "08:00", end: "10:00" }), /tombstone unavailable/);
    assert.deepEqual(rows(), before);
    assert.equal(announcements.length, 0);
  });
}

test("time that has not happened yet cannot be added", async (t) => {
  const h = fixture(t);
  const before = h.rows();
  for (const entry of [
    { date: "2026-10-22", start: "11:00", end: "12:02" },
    { date: "2026-10-23", start: "09:00", end: "10:00" },
    { date: "2026-10-22", start: "11:00", end: "01:00", overnight: true },
  ]) {
    const result = await h.save("POST", entry);
    assert.equal(result.status, 400);
    assert.match(result.body.error, /has not happened yet/);
  }
  assert.deepEqual(h.rows(), before);
  assert.equal((await h.save("POST", { date: "2026-10-22", start: "11:00", end: "12:00" })).status, 200);
  assert.equal(h.rows().length, 2);
});

test("an edit into the future is refused and leaves the recording alone", async (t) => {
  const h = fixture(t);
  const before = h.rows();
  const result = await h.save("PATCH", { id: "recorded-1", date: "2026-10-22", start: "08:00", end: "18:00" });
  assert.equal(result.status, 400);
  assert.match(result.body.error, /has not happened yet/);
  assert.deepEqual(h.rows(), before);
});

test("the future check uses the timesheet's timezone", async (t) => {
  const h = fixture(t, "Asia/Tokyo");
  h.sqlite.exec("DELETE FROM sessions");
  assert.equal((await h.save("POST", { date: "2026-10-22", start: "20:00", end: "21:00" })).status, 200);
  assert.equal(h.rows().at(-1).end_utc, "2026-10-22T12:00:00.000Z");
  assert.equal((await h.save("POST", { date: "2026-10-22", start: "20:00", end: "22:00" })).status, 400);
});

test("time on an empty day uses the last recording's zone, then one's own browser, then the delivery zone", async (t) => {
  const h = fixture(t, "Asia/Tokyo");
  const add = async (actor, timezone) => {
    const result = await h.save("POST", { date: "2026-10-12", start: "09:00", end: "10:00", timezone }, actor);
    assert.equal(result.status, 200);
    const row = h.sqlite.prepare("SELECT id, start_utc, timezone FROM sessions WHERE start_reason='manual'").get();
    h.sqlite.prepare("DELETE FROM sessions WHERE id=?").run(row.id);
    return [row.timezone, row.start_utc];
  };
  h.sqlite.exec(`DELETE FROM sessions;
    INSERT INTO sessions (id,user_id,start_utc,end_utc,timezone,start_reason) VALUES
      ('older-recording','ana','2026-10-01T08:00:00Z','2026-10-01T09:00:00Z','America/New_York','unlock'),
      ('latest-recording','ana','2026-10-05T08:00:00Z','2026-10-05T09:00:00Z','Europe/Berlin','unlock');`);
  const berlin = ["Europe/Berlin", "2026-10-12T07:00:00.000Z"];
  assert.deepEqual(await add("ana", "America/Los_Angeles"), berlin);
  assert.deepEqual(await add("boss", "America/Los_Angeles"), berlin);
  h.sqlite.exec("DELETE FROM sessions");
  assert.deepEqual(await add("ana", "America/New_York"), ["America/New_York", "2026-10-12T13:00:00.000Z"]);
  const tokyo = ["Asia/Tokyo", "2026-10-12T00:00:00.000Z"];
  assert.deepEqual(await add("boss", "America/New_York"), tokyo, "a manager's own clock is not the worker's");
  assert.deepEqual(await add("ana", "Not/AZone"), tokyo);
  assert.deepEqual(await add("ana", undefined), tokyo);
});
