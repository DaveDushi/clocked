import assert from "node:assert/strict";
import { test } from "node:test";
import { handleDesktopToday, handleHours, handleMobileHours, handleOwnManualSession } from "../.tmp-test/hours.js";
import { setSetting } from "../.tmp-test/settings.js";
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
  function edit(method, body, query = "", user = "alice") {
    const endpoint = new URL("https://clocked.test/mobile/manual-session" + query);
    const request = new Request(endpoint, { method, body: JSON.stringify(body) });
    return handleOwnManualSession(request, endpoint, env, { id: user, email: user + "@example.test" });
  }
  return { env, sqlite, url, edit, async get(query = "", user = "alice") {
    const response = await handleMobileHours(url(query), env, user, NOW);
    return { status: response.status, cache: response.headers.get("cache-control"), body: await response.json() };
  } };
}

test("the phone defaults to the current month with computer sessions and breaks, ignoring legacy activity", async (t) => {
  const { get } = fixture(t);
  const { status, cache, body } = await get();
  assert.equal(status, 200);
  assert.equal(cache, "no-store");
  assert.equal(body.period, "2026-09");
  assert.equal(body.today, "2026-09-02");
  assert.equal(body.totalMinutes, 300);
  assert.equal(body.weekMinutes, 360);
  assert.deepEqual(body.projects, []);
  assert.deepEqual(body.projectSpans, []);
  assert.deepEqual(body.recordedDays[0].breaks, [{ start: "12:00", end: "13:00", minutes: 60, cause: "lock" }]);
  assert.deepEqual(body.sessions.map((s) => s.id), ["s1", "s2"]);
  assert.deepEqual(body.teams, []);
});

test("the phone and the dashboard return the same month", async (t) => {
  const { env, url, get } = fixture(t);
  const { teams, editPermission, editWork, ...phone } = (await get("?period=2026-08")).body;
  assert.equal(editPermission, "full");
  assert.equal(editWork, "");
  const web = await (await handleHours(url("?period=2026-08"), env, { id: "alice", email: "alice@example.test" })).json();
  delete phone.today; delete web.today;
  assert.deepEqual(phone, web);
  assert.equal(phone.weekMinutes, undefined);
});

test("a computer's day counts every device once, from its own midnight", async (t) => {
  const { env, sqlite } = fixture(t);
  const add = sqlite.prepare("INSERT INTO sessions(id,user_id,start_utc,end_utc,start_reason,end_reason) VALUES(?,'alice',?,?,'unlock','lock')");
  add.run("late", "2026-09-01T23:00:00.000Z", "2026-09-02T01:00:00.000Z");
  add.run("laptop", "2026-09-02T09:00:00.000Z", "2026-09-02T12:00:00.000Z");
  add.run("phone", "2026-09-02T11:00:00.000Z", "2026-09-02T13:00:00.000Z");
  sqlite.exec("INSERT INTO sessions(id,user_id,start_utc,end_utc,start_reason,end_reason) VALUES('theirs','bob','2026-09-02T14:00:00.000Z','2026-09-02T15:00:00.000Z','unlock','lock')");
  const today = async (since) => {
    const url = new URL("https://clocked.test/desktop/today?since=" + since);
    const response = await handleDesktopToday(url, env, "alice", NOW.getTime());
    return response.status === 200 ? (await response.json()).spans.map((span) => span.map((ms) => new Date(ms).toISOString().slice(11, 16))) : response.status;
  };
  assert.deepEqual(await today("2026-09-02T00:00:00Z"), [["00:00", "01:00"], ["09:00", "13:00"]]);
  assert.equal(await today("2026-08-30T00:00:00Z"), 400);
  assert.equal(await today("2026-09-03T00:00:00Z"), 400);
  assert.equal(await today(""), 400);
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
  assert.equal(all.editPermission, "none");
  assert.equal(all.editWork, null);
  assert.equal((await get("?work=")).body.editPermission, "full");
  assert.equal((await get("?work=a")).body.editPermission, "none");
  assert.equal(all.totalMinutes, 300);
  assert.equal((await get("?work=a")).body.totalMinutes, 120);
  assert.equal((await get("?work=b")).body.totalMinutes, 0);
  assert.equal((await get("?work=")).body.totalMinutes, 180);
});

const entry = { date: "2026-09-01", start: "22:00", end: "01:00", overnight: true, timezone: "UTC" };

test("phone edits replace the full overnight entry, visible on the dashboard, and cannot affect other accounts", async (t) => {
  const { edit, get, env, url } = fixture(t);
  assert.equal((await edit("POST", entry, "?work=")).status, 200);
  const slices = (await get()).body.sessions.filter(s => s.entry === "added");
  assert.equal(slices.length, 2);
  const { id, sessionStartUtc, sessionEndUtc } = slices[1];
  assert.equal(id, slices[0].id);
  assert.equal(sessionStartUtc, "2026-09-01T22:00:00.000Z");
  assert.equal(sessionEndUtc, "2026-09-02T01:00:00.000Z");
  assert.equal((await edit("DELETE", { id }, "?userId=alice", "bob")).status, 404);
  assert.equal((await edit("PATCH", { ...entry, id, overnight: false })).status, 400);
  const replacement = await (await edit("PATCH", { ...entry, id, end: "02:00" })).json();
  assert.ok(replacement.id && replacement.id !== id);
  const web = await (await handleHours(url("?period=2026-09"), env, { id: "alice", email: "alice@example.test" })).json();
  assert.equal(web.totalMinutes, 540);
  assert.equal(web.sessions.find(s => s.id === replacement.id).entry, "edited");
  assert.equal((await edit("DELETE", { id: replacement.id })).status, 200);
  assert.equal((await get()).body.totalMinutes, 300);
});

test("a single team's permissions are enforced even with a hidden filter or stale mobile permissions", async (t) => {
  const { sqlite, env, get, edit } = fixture(t);
  sqlite.exec(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES('a','Alpha','a','{"plan":"team"}',1);
    INSERT INTO member(id,organizationId,userId,role,createdAt) VALUES('ma','a','alice','member',1)`);
  const { body } = await get();
  assert.deepEqual(body.teams, []);
  assert.equal(body.editWork, "a");
  assert.equal(body.editPermission, "none");
  assert.equal((await edit("POST", entry)).status, 403);
  assert.equal((await edit("POST", entry, "?work=")).status, 403);
  assert.equal((await edit("POST", entry, "?work=unknown")).status, 403);
  await setSetting(env, "org:a:worker_edit_permission", "add_only");
  assert.equal((await get()).body.editPermission, "add_only");
  assert.equal((await edit("POST", entry, "?work=a")).status, 200);
  const { id } = (await get()).body.sessions.find(s => s.entry === "added");
  assert.equal((await edit("PATCH", { ...entry, id }, "?work=a")).status, 403);
  assert.equal((await edit("DELETE", { id }, "?work=a")).status, 403);
  assert.equal((await edit("DELETE", { id }, "?work=")).status, 404);
  await setSetting(env, "org:a:worker_edit_permission", "full");
  assert.equal((await get()).body.editPermission, "full");
  await setSetting(env, "org:a:worker_edit_permission", "none");
  assert.equal((await edit("DELETE", { id }, "?work=a")).status, 403);
});
