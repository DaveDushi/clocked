import assert from "node:assert/strict";
import { test } from "node:test";
import { handleDesktopToday, handleHours, handleMobileHours, handleOwnManualSession } from "../.tmp-test/hours.js";
import { buildTimesheet } from "../.tmp-test/report.js";
import { setSetting } from "../.tmp-test/settings.js";
import { workScope } from "../.tmp-test/team-scope.js";
import { workState } from "../.tmp-test/work-teams.js";
import { queryPlan, recordQueries, testDatabase } from "./helpers/database.mjs";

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

test("the week total comes from the same read and leaves the month as it was", async (t) => {
  const { env, sqlite, url } = fixture(t);
  const session = sqlite.prepare("INSERT INTO sessions(id,user_id,start_utc,end_utc,start_reason,end_reason,timezone,edited_by) VALUES(?,'alice',?,?,'unlock','lock',?,?)");
  // Alice joined Alpha in the middle of the week, with a paid lunch, overtime and projects.
  sqlite.exec(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES('a','Alpha','a','{"plan":"team"}',1);
    INSERT INTO member(id,organizationId,userId,role,createdAt) VALUES('ma','a','alice','member',1);
    INSERT INTO org_time_policy(organizationId,paid_lunch_minutes,overtime_mode,overtime_threshold_minutes) VALUES('a',30,'weekly',600);
    INSERT INTO projects(id,organization_id,name,created_by,created_at) VALUES('p','a','Site','alice',1),('q','a','Office','alice',1);
    INSERT INTO project_change(id,user_id,organization_id,at_ms,project_id,created_at) VALUES('c1','alice','a',1,'p',1);
    UPDATE work_change SET at_ms=${Date.parse("2026-08-31T09:30:00Z")} WHERE user_id='alice'`);
  sqlite.prepare("INSERT INTO project_change(id,user_id,organization_id,at_ms,project_id,created_at) VALUES('c2','alice','a',?,'q',1)").run(Date.parse("2026-09-01T10:00:00Z"));
  session.run("lunch-1", "2026-08-31T10:00:00.000Z", "2026-08-31T12:00:00.000Z", "UTC", null);
  session.run("lunch-2", "2026-08-31T12:45:00.000Z", "2026-08-31T18:00:00.000Z", "UTC", null);
  session.run("edited", "2026-09-02T08:00:00.000Z", "2026-09-02T17:00:00.000Z", "Asia/Tokyo", "alice");
  session.run("sunday", "2026-08-30T08:00:00.000Z", "2026-08-30T17:00:00.000Z", "UTC", null);
  const { changes } = await workState(env, "alice");
  const month = { env, period: "2026-09", userId: "alice", timezone: "UTC", now: NOW };
  let checked = 0;
  for (const [scope, organizationId] of [[{ kind: "personal" }], [workScope(changes, "a"), "a"], [workScope(changes, null)]]) {
    const direct = await buildTimesheet({ ...month, period: "2026-08-31", scope, organizationId });
    const { weekMinutes, ...both } = await buildTimesheet({ ...month, scope, organizationId, weekOf: "2026-08-31" });
    assert.equal(weekMinutes, direct.report.totalMinutes);
    assert.deepEqual(both, await buildTimesheet({ ...month, scope, organizationId }));
    checked += weekMinutes;
  }
  assert.ok(checked > 0);
  // At the end of a month the week reaches into the next one.
  session.run("october", "2026-10-01T08:00:00.000Z", "2026-10-01T09:00:00.000Z", "UTC", null);
  const later = { ...month, now: new Date("2026-10-01T10:00:00Z"), scope: { kind: "personal" } };
  assert.equal((await buildTimesheet({ ...later, weekOf: "2026-09-28" })).weekMinutes, 60);
  assert.equal((await buildTimesheet({ ...later, weekOf: "2026-09-28" })).report.totalMinutes, (await buildTimesheet(later)).report.totalMinutes);

  const queries = recordQueries(t, env.DB);
  const count = (text) => queries.filter((sql) => sql.includes(text)).length;
  const primary = "SELECT m.id, m.organizationId, m.role, m.createdAt, o.name, o.metadata";
  const web = await (await handleHours(url("?period=" + new Date().toISOString().slice(0, 7)), env, { id: "alice", email: "alice@example.test" })).json();
  assert.equal(typeof web.weekMinutes, "number");
  assert.deepEqual([count("FROM sessions"), count(primary)], [1, 1]);
  queries.length = 0;
  await handleMobileHours(url("?work=a"), env, "alice", NOW);
  assert.deepEqual([count("FROM sessions"), count(primary), count("FROM work_member"), count("FROM work_change")], [1, 0, 1, 1]);
});

test("a month opens with the project picked last before it, and reads no older switch", async (t) => {
  const { env, sqlite } = fixture(t);
  sqlite.exec(`INSERT INTO projects(id,owner_user_id,name,created_by,created_at) VALUES('old','alice','Old','alice',1),('eve','alice','Eve','alice',1),('new','alice','New','alice',1)`);
  const pick = sqlite.prepare("INSERT INTO project_change(id,user_id,at_ms,project_id,created_at) VALUES(?,'alice',?,?,1)");
  for (const [project, at] of [["old", "2026-03-01T08:00:00Z"], ["eve", "2026-08-31T08:00:00Z"], ["new", "2026-09-01T10:00:00Z"]]) pick.run(project, Date.parse(at), project);
  const queries = recordQueries(t, env.DB);
  const { projects } = await buildTimesheet({ env, period: "2026-09", userId: "alice", timezone: "UTC", now: NOW, scope: { kind: "personal" } });
  assert.deepEqual(projects.map((p) => [p.name, p.minutes]).sort(), [["Eve", 60], ["New", 240]]);
  const plan = queryPlan(sqlite, queries.find((sql) => sql.startsWith("SELECT * FROM project_change")));
  assert.match(plan, /project_change_time \(user_id=\? AND organization_id=\? AND at_ms>\? AND at_ms<\?\)/);
});

test("the selected team's sent date takes precedence over primary membership and still includes personal sends", async t => {
  const { env, sqlite, get, url } = fixture(t);
  sqlite.exec(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES
      ('a','Alpha','a','{"plan":"team"}',1),('b','Beta','b','{"plan":"team"}',1);
    INSERT INTO member(id,organizationId,userId,role,createdAt) VALUES
      ('ma','a','alice','member',1),('mb','b','alice','owner',2);
    INSERT INTO settings (key,value) VALUES
      ('org:a:sent:2026-09','{"alice":"2026-10-03T00:00:00Z"}'),
      ('org:b:sent:2026-09','{"alice":"2026-10-01T00:00:00Z"}')`);
  assert.equal((await get()).body.sent, "2026-10-03T00:00:00Z");
  assert.equal((await get("?work=b")).body.sent, "2026-10-01T00:00:00Z");
  const web = await handleHours(url("?period=2026-09&work=b"), env, { id: "alice", email: "alice@example.test" });
  assert.equal((await web.json()).sent, "2026-10-01T00:00:00Z");
  await setSetting(env, "user:alice:sent:2026-09", JSON.stringify({ alice: "2026-10-02T00:00:00Z" }));
  assert.equal((await get("?work=b")).body.sent, "2026-10-02T00:00:00Z");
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

test("day totals and timesheets read only the requested dates from the index", async (t) => {
  const { env, sqlite, get } = fixture(t);
  const queries = recordQueries(t, env.DB);
  await handleDesktopToday(new URL("https://clocked.test/desktop/today?since=2026-09-02T00:00:00Z"), env, "alice", NOW.getTime());
  const [today] = queries.splice(0);
  assert.match(queryPlan(sqlite, today), /COVERING INDEX idx_sessions_user_end \(user_id=\? AND end_utc>\?\)/);
  await get();
  const sheet = queries.find((sql) => sql.includes("FROM sessions"));
  assert.match(queryPlan(sqlite, sheet), /INDEX idx_sessions_user_end \(user_id=\? AND end_utc>\?\)/);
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
