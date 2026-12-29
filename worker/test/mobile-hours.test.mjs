import assert from "node:assert/strict";
import { test } from "node:test";
import { handleHours, handleMobileHours } from "../.tmp-test/hours.js";
import { testDatabase } from "./helpers/database.mjs";

const NOW = new Date("2026-09-02T18:00:00Z");

function fixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  for (const id of ["alice", "bob"]) {
    sqlite.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES (?, ?, ?, 1, 1, 1)").run(id, id, id + "@example.test");
  }
  const session = (id, user, start, end) => sqlite.prepare(
    "INSERT INTO sessions(id,user_id,start_utc,end_utc,start_reason,end_reason,timezone) VALUES(?,?,?,?,'unlock','lock','UTC')",
  ).run(id, user, start, end);
  // The week of 2 September begins on Monday 31 August.
  session("aug", "alice", "2026-08-31T09:00:00.000Z", "2026-08-31T10:00:00.000Z");
  session("s1", "alice", "2026-09-01T09:00:00.000Z", "2026-09-01T12:00:00.000Z");
  session("s2", "alice", "2026-09-01T13:00:00.000Z", "2026-09-01T15:00:00.000Z");
  session("other", "bob", "2026-09-01T09:00:00.000Z", "2026-09-01T17:00:00.000Z");
  sqlite.exec("INSERT INTO activity_day(user_id,day,app,project,secs,updated_at) VALUES('alice','2026-09-01','Code','Clocked',3600,'x')");
  const env = { DB, REPORT_TZ: "UTC" };
  const url = (query) => new URL("https://clocked.test/mobile/hours" + query);
  return { env, sqlite, url, async get(query = "", user = "alice") {
    const response = await handleMobileHours(url(query), env, user, NOW);
    return { status: response.status, cache: response.headers.get("cache-control"), body: await response.json() };
  } };
}

test("the phone defaults to the current month with computer sessions and breaks, without projects", async (t) => {
  const { get } = fixture(t);
  const { status, cache, body } = await get();
  assert.equal(status, 200);
  assert.equal(cache, "no-store");
  assert.equal(body.period, "2026-09");
  assert.equal(body.today, "2026-09-02");
  assert.equal(body.totalMinutes, 300);
  assert.equal(body.weekMinutes, 360);
  assert.equal("projects" in body, false);
  assert.deepEqual(body.recordedDays[0].breaks, [{ start: "12:00", end: "13:00", minutes: 60, cause: "lock" }]);
  assert.deepEqual(body.sessions.map((s) => s.id), ["s1", "s2"]);
  assert.deepEqual(body.teams, []);
});

test("apart from projects, the phone and the dashboard return the same month", async (t) => {
  const { env, url, get } = fixture(t);
  const { teams, ...phone } = (await get("?period=2026-08")).body;
  const { projects, ...web } = await (await handleHours(url("?period=2026-08"), env, { id: "alice", email: "alice@example.test" })).json();
  delete phone.today; delete web.today;
  assert.deepEqual(phone, web);
  assert.equal(phone.weekMinutes, undefined);
});

test("only the token's account is returned and bad periods are refused", async (t) => {
  const { get } = fixture(t);
  assert.equal((await get("", "bob")).body.totalMinutes, 480);
  assert.equal((await get("?period=2026-13")).status, 400);
  assert.equal((await get("", "nobody")).status, 401);
});

test("someone in two teams can filter by either one or by personal time", async (t) => {
  const { sqlite, get } = fixture(t);
  sqlite.exec(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES('a','Alpha','a','{"plan":"team"}',1),('b','Beta','b','{"plan":"team"}',1);
    INSERT INTO member(id,organizationId,userId,role,createdAt) VALUES('ma','a','alice','member',1),('mb','b','alice','member',1);
    DELETE FROM work_change WHERE user_id='alice'`);
  sqlite.prepare("INSERT INTO work_change(user_id,at_ms,org) VALUES('alice',?,'a')").run(Date.parse("2026-09-01T12:30:00Z"));
  const all = (await get()).body;
  assert.deepEqual(all.teams, [{ id: "a", name: "Alpha" }, { id: "b", name: "Beta" }]);
  assert.equal(all.totalMinutes, 300);
  assert.equal((await get("?work=a")).body.totalMinutes, 120);
  assert.equal((await get("?work=b")).body.totalMinutes, 0);
  assert.equal((await get("?work=")).body.totalMinutes, 180);
});
