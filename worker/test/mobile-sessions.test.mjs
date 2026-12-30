import assert from "node:assert/strict";
import { test } from "node:test";
import { handleDesktopToday, uploadedToday } from "../.tmp-test/hours.js";
import { handleIngest } from "../.tmp-test/ingest.js";
import { handleManualSession } from "../.tmp-test/manual-session.js";
import { MOBILE_SESSION_CAP_MS as CAP, capMobileSessions, handleMobileSessions } from "../.tmp-test/mobile-sessions.js";
import { buildTimesheet } from "../.tmp-test/report.js";
import { countTrips, queryPlan, recordQueries, testDatabase } from "./helpers/database.mjs";

const HOUR = 3600000;
const T0 = Date.parse("2026-09-01T08:00:00.123Z");
const A = "0B9E7C1D-B7B0-4477-A8C1-579BA264AD40";
const B = "1b9e7c1d-b7b0-4477-a8c1-579ba264ad41";
const personal = { kind: "personal" };

function fixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  for (const id of ["alice", "bob"]) {
    sqlite.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES (?, ?, ?, 1, 1, 1)").run(id, id, id + "@example.test");
  }
  const env = { DB, REPORT_TZ: "UTC" };
  async function call(now, body, user = "alice") {
    const response = await handleMobileSessions(new Request("https://clocked.test/mobile/sessions",
      body ? { method: "POST", body: JSON.stringify(body) } : {}), env, user, now);
    return { status: response.status, ...await response.json() };
  }
  return {
    env, sqlite, call,
    start: (now, id = A, user) => call(now, { action: "start", id }, user),
    stop: (now, id = A, user) => call(now, { action: "stop", id }, user),
    edit: (now, endMs, id = A, user) => call(now, { action: "edit", id, endMs }, user),
    sheet: (userId = "alice") => buildTimesheet({ env, scope: personal, period: "2026-09", userId }),
    count: (table) => sqlite.prepare(`SELECT count(*) AS n FROM ${table}`).get().n,
  };
}

function team(sqlite, permission) {
  sqlite.exec(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES('org','Org','org','{"plan":"team"}',1);
    INSERT INTO member(id,organizationId,userId,role,createdAt) VALUES('m','org','alice','member',1)`);
  if (permission) sqlite.prepare("INSERT INTO settings VALUES('org:org:worker_edit_permission', ?)").run(permission);
}

test("start and stop use server time and retries change nothing", async (t) => {
  const { start, stop, call, sheet } = fixture(t);
  const active = { id: A, startMs: T0, endMs: null, needsReview: false };
  assert.deepEqual(await start(T0), { status: 200, sessions: [active] });
  assert.deepEqual((await start(T0 + 5000)).sessions, [active]);
  assert.deepEqual((await start(T0 + 6000, A.toLowerCase())).sessions, [active]);
  assert.equal((await sheet()).report.totalMinutes, 0);
  const done = { ...active, endMs: T0 + HOUR };
  assert.deepEqual((await stop(T0 + HOUR)).sessions, [done]);
  assert.deepEqual((await stop(T0 + 2 * HOUR)).sessions, [done]);
  assert.deepEqual((await start(T0 + 2 * HOUR)).sessions, [done]);
  assert.deepEqual((await call(T0 + 2 * HOUR)).sessions, [done]);
  assert.equal((await sheet()).report.totalMinutes, 60);
});

test("each phone session request is one D1 round trip, except an edit", async (t) => {
  const { env, sqlite } = fixture(t);
  const counts = countTrips(t, env.DB);
  let now = T0;
  const request = async (action, id = A) => {
    counts.trips = 0;
    now += 60_000;
    const { status } = await handleMobileSessions(new Request("https://clocked.test/mobile/sessions?since=" + (now - HOUR),
      action ? { method: "POST", body: JSON.stringify({ action, id }) } : {}), env, "alice", now);
    return [status, counts.trips];
  };
  assert.deepEqual(await request(), [200, 1]);
  for (const action of ["start", "start", "pause", "resume"]) assert.deepEqual(await request(action), [200, 1], action);
  const open = () => sqlite.prepare("SELECT id FROM mobile_session WHERE end_ms IS NULL").get()?.id;
  assert.notEqual(open(), A, "resuming opened a new row");
  assert.deepEqual(await request("stop", open()), [200, 1]);
  assert.equal(open(), undefined);
  sqlite.exec("INSERT INTO settings(key,value) VALUES('user:alice:tracking','off')");
  assert.deepEqual(await request("start", B), [409, 1]);
  assert.equal(sqlite.prepare("SELECT count(*) AS n FROM mobile_session WHERE id = ?").get(B).n, 0);
});

test("the reply lists running, recent and unreviewed sessions without reading every old one", async (t) => {
  const { env, sqlite, start, stop, call, edit } = fixture(t);
  const id = (n) => `${n}b9e7c1d-b7b0-4477-a8c1-579ba264ad40`;
  const DAY = 24 * HOUR;
  await start(T0, id(1)); await stop(T0 + HOUR, id(1));
  // Left running, so both reach the limit. Only the second is reviewed.
  await start(T0 + DAY, id(2)); await call(T0 + 2 * DAY);
  await start(T0 + 2 * DAY, id(3)); await call(T0 + 3 * DAY);
  await edit(T0 + 3 * DAY, T0 + 2 * DAY + HOUR, id(3));
  await start(T0 + 20 * DAY, id(4)); await stop(T0 + 20 * DAY + HOUR, id(4));
  await start(T0 + 21 * DAY, id(5));
  const queries = recordQueries(t, env.DB);
  const { sessions } = await call(T0 + 21 * DAY + HOUR);
  assert.deepEqual(sessions.map((s) => [s.id, s.needsReview]), [[id(5), false], [id(4), false], [id(2), true]]);
  const plan = queryPlan(sqlite, queries.find((sql) => sql.includes("FROM mobile_session m")));
  assert.match(plan, /SEARCH m USING INDEX mobile_session_user_start \(user_id=\?\)/);
  assert.match(plan, /SEARCH s USING INDEX sqlite_autoindex_sessions_1 \(id=\?\)/);
  assert.match(plan, /SEARCH s USING INDEX idx_sessions_replaces \(replaces_id=\?\)/);
  assert.doesNotMatch(plan, /SCAN|TEMP B-TREE/);
});

test("phone-only accounts retain the timezone at clock-in", async (t) => {
  const { call, stop, sqlite } = fixture(t);
  await call(T0, { action: "start", id: A, timezone: "Asia/Jerusalem" });
  await stop(T0 + HOUR);
  assert.equal(sqlite.prepare("SELECT timezone FROM sessions WHERE id = ?").get(A).timezone, "Asia/Jerusalem");
});

test("only one session runs per user and stale stops leave it alone", async (t) => {
  const { start, stop, sqlite } = fixture(t);
  await start(T0);
  assert.deepEqual((await start(T0 + 1, B)).sessions.map((s) => s.id), [A]);
  assert.throws(() => sqlite.prepare("INSERT INTO mobile_session(id,user_id,start_ms) VALUES('x','alice',1)").run(), /UNIQUE/);
  await stop(T0 + HOUR);
  const next = "2b9e7c1d-b7b0-4477-a8c1-579ba264ad42";
  await start(T0 + 2 * HOUR, next);
  const { sessions } = await stop(T0 + 3 * HOUR, A);
  assert.deepEqual(sessions.map((s) => [s.id, s.endMs]), [[next, null], [A, T0 + HOUR]]);
});

test("a stop that arrives before its start prevents that start", async (t) => {
  const { start, stop } = fixture(t);
  assert.deepEqual(await stop(T0), { status: 200, sessions: [] });
  assert.deepEqual((await start(T0 + 100)).sessions, []);
  assert.equal((await start(T0 + 200, B)).sessions.length, 1);
});

test("the scheduled cap closes sessions at exactly 8 hours without the app", async (t) => {
  const { env, start, stop, call, sheet, sqlite } = fixture(t);
  await start(T0);
  await capMobileSessions(env, T0 + CAP - 1);
  assert.equal((await call(T0 + CAP - 1)).sessions[0].endMs, null);
  await capMobileSessions(env, T0 + CAP + 60000);
  assert.equal(sqlite.prepare("SELECT end_utc FROM sessions").get().end_utc, new Date(T0 + CAP).toISOString());
  const flagged = { id: A, startMs: T0, endMs: T0 + CAP, needsReview: true };
  assert.deepEqual((await stop(T0 + 20 * HOUR)).sessions, [flagged]);
  const { report, sessions } = await sheet();
  assert.equal(report.totalMinutes, 480);
  assert.equal(sessions[0].end_reason, "limit");
  assert.deepEqual((await call(T0 + 60 * 24 * HOUR)).sessions, [flagged], "old flagged sessions stay listed");
});

test("the request path also caps, and a new session can start afterwards", async (t) => {
  const { start } = fixture(t);
  await start(T0);
  const { sessions } = await start(T0 + CAP, B);
  assert.deepEqual(sessions.map((s) => [s.id, s.endMs, s.needsReview]), [[B, null, false], [A, T0 + CAP, true]]);
});

test("old completed sessions leave the list", async (t) => {
  const { start, stop, call } = fixture(t);
  await start(T0);
  await stop(T0 + HOUR);
  assert.equal((await call(T0 + 7 * 24 * HOUR)).sessions.length, 1);
  assert.equal((await call(T0 + 8 * 24 * HOUR)).sessions.length, 0);
});

test("editing corrects the report once, clears review and preserves the original", async (t) => {
  const { start, edit, sheet, sqlite, count } = fixture(t);
  await start(T0);
  const later = T0 + 10 * HOUR;
  const fixed = await edit(later, T0 + 2 * HOUR);
  assert.deepEqual(fixed.sessions, [{ id: A, startMs: T0, endMs: T0 + 2 * HOUR, needsReview: false }]);
  assert.deepEqual((await edit(later, T0 + 2 * HOUR)).sessions, fixed.sessions);
  assert.equal(count("sessions"), 1);
  await edit(later, T0 + 3 * HOUR);
  const { report, sessions } = await sheet();
  assert.equal(report.totalMinutes, 180);
  assert.deepEqual(sessions.map((s) => [s.entry, s.editor]), [["edited", "self"]]);
  assert.equal(sqlite.prepare("SELECT replaces_id FROM sessions").get().replaces_id, A);
  assert.deepEqual({ ...sqlite.prepare("SELECT start_ms, end_ms, capped FROM mobile_session").get() },
    { start_ms: T0, end_ms: T0 + CAP, capped: 1 });
});

test("confirming the full 8 hours clears review", async (t) => {
  const { start, edit } = fixture(t);
  await start(T0);
  const { sessions } = await edit(T0 + 9 * HOUR, T0 + CAP);
  assert.deepEqual([sessions[0].endMs, sessions[0].needsReview], [T0 + CAP, false]);
});

test("concurrent edits leave one replacement", async (t) => {
  const { env, start, edit, count } = fixture(t);
  await start(T0);
  await capMobileSessions(env, T0 + CAP);
  let nested = false;
  const batch = env.DB.batch;
  env.DB.batch = async (statements) => {
    if (!nested) { nested = true; await edit(T0 + 9 * HOUR, T0 + HOUR); }
    return batch(statements);
  };
  const { sessions } = await edit(T0 + 9 * HOUR, T0 + 2 * HOUR);
  assert.equal(count("sessions"), 1);
  assert.deepEqual(sessions.map((s) => s.endMs), [T0 + HOUR]);
});

test("edit validation", async (t) => {
  const { start, edit, call } = fixture(t);
  assert.equal((await edit(T0, T0)).status, 404);
  await start(T0);
  assert.equal((await edit(T0 + HOUR, T0 + 1000)).status, 409);
  const now = T0 + 9 * HOUR;
  for (const end of [undefined, null, "1", 1.5, T0, T0 + CAP + 1, now + 1]) assert.equal((await edit(now, end)).status, 400);
  for (const body of [{ action: "start", id: "nope" }, { action: "start" }, { action: "unknown", id: A }, []]) {
    assert.equal((await call(now, body)).status, 400);
  }
});

test("phone and desktop time overlap once and desktop rows are untouched", async (t) => {
  const { env, start, stop, sheet, sqlite, count } = fixture(t);
  const upload = (id, from, to) => handleIngest(new Request("https://clocked.test/sessions", { method: "POST", body: JSON.stringify({ sessions: [
    { id, start_utc: new Date(from).toISOString(), end_utc: new Date(to).toISOString(), start_reason: "unlock", end_reason: "lock", timezone: "Europe/Berlin" },
  ] }) }), env, "alice");
  // Ingest rejects implausible dates relative to the real clock, so seed the row directly.
  sqlite.prepare("INSERT INTO sessions(id,user_id,start_utc,end_utc,timezone,start_reason,end_reason) VALUES('desktop-0001','alice',?,?,'Europe/Berlin','unlock','lock')")
    .run(new Date(T0).toISOString(), new Date(T0 + 2 * HOUR).toISOString());
  const before = { ...sqlite.prepare("SELECT * FROM sessions WHERE id='desktop-0001'").get() };
  await start(T0 + HOUR);
  await stop(T0 + 3 * HOUR);
  await stop(T0 + 3 * HOUR, "desktop-0001");
  const { report, sessions } = await sheet();
  assert.equal(report.totalMinutes, 180);
  assert.deepEqual(sessions.map((s) => s.timezone), ["Europe/Berlin", "Europe/Berlin"]);
  assert.deepEqual({ ...sqlite.prepare("SELECT * FROM sessions WHERE id='desktop-0001'").get() }, before);
  assert.equal((await upload("desktop-0002", Date.now() - HOUR, Date.now())).status, 200);
  assert.equal(count("mobile_session"), 1);
});

test("a desktop session id cannot be started, listed or edited from the phone", async (t) => {
  const { start, stop, edit, sqlite } = fixture(t);
  sqlite.prepare("INSERT INTO sessions(id,user_id,start_utc,end_utc) VALUES(?,'alice',?,?)")
    .run(B, new Date(T0).toISOString(), new Date(T0 + HOUR).toISOString());
  assert.equal((await start(T0 + HOUR, B)).status, 409);
  assert.deepEqual((await stop(T0 + HOUR, B)).sessions, []);
  assert.equal((await edit(T0 + HOUR, T0 + 1000, B)).status, 404);
});

test("accounts cannot see or change each other's sessions", async (t) => {
  const { start, stop, edit, call } = fixture(t);
  await start(T0);
  assert.equal((await start(T0, A, "bob")).status, 409);
  assert.deepEqual((await stop(T0 + 1, A, "bob")).sessions, []);
  assert.equal((await edit(T0 + 9 * HOUR, T0 + HOUR, A, "bob")).status, 404);
  assert.equal((await call(T0 + 2)).sessions[0].endMs, null);
});

test("dashboard corrections and deletions show on the phone", async (t) => {
  const { env, start, stop, call } = fixture(t);
  const url = new URL("https://clocked.test/api/manual-session");
  const manual = (method, body) => handleManualSession(new Request(url, { method, body: JSON.stringify(body) }), url, env, "alice", "alice", "UTC", personal);
  await start(T0);
  await call(T0 + CAP);
  const { id } = await (await manual("PATCH", { id: A, date: "2026-09-01", start: "08:30", end: "10:00" })).json();
  assert.deepEqual((await call(T0 + CAP)).sessions,
    [{ id: A, startMs: Date.parse("2026-09-01T08:30:00Z"), endMs: Date.parse("2026-09-01T10:00:00Z"), needsReview: false }]);
  await manual("DELETE", { id });
  assert.deepEqual((await call(T0 + CAP)).sessions, []);
  assert.deepEqual((await stop(T0 + CAP)).sessions, []);
});

test("team permission limits ordinary edits but not resolving a capped session", async (t) => {
  for (const permission of [undefined, "add_only", "full"]) {
    const { start, stop, edit, sqlite } = fixture(t);
    team(sqlite, permission);
    await start(T0);
    await stop(T0 + HOUR);
    assert.equal((await edit(T0 + 3 * HOUR, T0 + 2 * HOUR)).status, permission === "full" ? 200 : 403);
    await start(T0 + 3 * HOUR, B);
    const now = T0 + 12 * HOUR;
    assert.equal((await edit(now, T0 + 4 * HOUR, B)).status, 200);
    assert.equal((await edit(now, T0 + 4 * HOUR, B)).status, 200, "retry");
    assert.equal((await edit(now, T0 + 5 * HOUR, B)).status, permission === "full" ? 200 : 403);
  }
});

test("turning tracking off blocks new sessions but not stopping", async (t) => {
  const { start, stop, sqlite } = fixture(t);
  await start(T0);
  sqlite.exec("INSERT INTO settings VALUES('user:alice:tracking','off')");
  assert.equal((await start(T0 + 1)).status, 200);
  assert.equal((await stop(T0 + HOUR)).sessions[0].endMs, T0 + HOUR);
  assert.equal((await start(T0 + HOUR, B)).status, 409);
});

test("published timestamps keep millisecond precision", (t) => {
  const { sqlite } = fixture(t);
  const add = sqlite.prepare("INSERT INTO mobile_session(id,user_id,start_ms) VALUES(?,'alice',?)");
  const close = sqlite.prepare("UPDATE mobile_session SET end_ms=? WHERE id=?");
  const read = sqlite.prepare("SELECT start_utc,end_utc FROM sessions WHERE id=?");
  for (let i = 0; i < 1000; i++) {
    const from = T0 - 123 + 59000 + i, to = from + 1000;
    add.run("ms-" + i, from);
    close.run(to, "ms-" + i);
    assert.deepEqual({ ...read.get("ms-" + i) }, { start_utc: new Date(from).toISOString(), end_utc: new Date(to).toISOString() });
  }
});

test("breaks preserve the shift, exclude gaps and ignore stale actions", async (t) => {
  const { start, call, stop, sheet } = fixture(t);
  await start(T0);
  const pause = { action: "pause", id: A }, resume = { action: "resume", id: A };
  await call(T0 + 1, pause, "bob");
  assert.equal((await call(T0 + 2)).sessions[0].pausedMs, undefined);
  await call(T0 + HOUR, pause);
  assert.equal((await call(T0 + HOUR + 1, pause)).sessions[0].pausedMs, T0 + HOUR);
  const next = (await call(T0 + 2 * HOUR, resume)).sessions[0];
  assert.equal(next.shiftId, A);
  assert.equal(next.workedMs, HOUR);
  for (const stale of [resume, pause]) assert.deepEqual((await call(T0 + 2 * HOUR + 1, stale)).sessions[0], next);
  await call(T0 + 3 * HOUR, { action: "pause", id: next.id });
  const last = (await call(T0 + 4 * HOUR, { action: "resume", id: next.id })).sessions[0];
  assert.equal(last.workedMs, 2 * HOUR);
  assert.equal(last.shiftStartMs, T0);
  await call(T0 + 5 * HOUR, { action: "pause", id: last.id });
  await stop(T0 + 6 * HOUR, last.id);
  assert.equal((await sheet()).report.totalMinutes, 180);
});

test("original deadline closes a break or caps the resumed interval", async (t) => {
  for (const resume of [false, true]) {
    const { start, call, sheet } = fixture(t);
    await start(T0);
    await call(T0 + HOUR, { action: "pause", id: A });
    if (resume) await call(T0 + 2 * HOUR, { action: "resume", id: A });
    const latest = (await call(T0 + CAP)).sessions[0];
    assert.equal(latest.endMs, T0 + (resume ? CAP : HOUR));
    assert.equal(latest.needsReview, resume);
    assert.equal((await sheet()).report.totalMinutes, resume ? 420 : 60);
  }
});

test("a computer's day counts a running phone session up to now, its pause or the limit", async (t) => {
  const { env, sqlite } = fixture(t);
  const midnight = Date.parse("2026-09-01T00:00:00Z");
  const since = new Date(midnight).toISOString();
  const phone = async (now, body, user = "alice") => (await handleMobileSessions(
    new Request("https://clocked.test/mobile/sessions?since=" + midnight, body ? { method: "POST", body: JSON.stringify(body) } : {}), env, user, now)).json();
  const today = async (now, user = "alice") =>
    (await (await handleDesktopToday(new URL("https://clocked.test/desktop/today?since=" + since), env, user, now)).json()).spans;

  await phone(T0, { action: "start", id: A });
  await phone(T0 + HOUR / 2, { action: "start", id: B }, "bob");
  assert.deepEqual(await today(T0 + HOUR), [[T0, T0 + HOUR]]);
  const upload = new URL("https://clocked.test/sessions?since=" + since);
  assert.deepEqual((await uploadedToday(upload, env, "alice", T0 + HOUR)).today, [[T0, T0 + HOUR]]);
  assert.deepEqual((await phone(T0 + HOUR)).today, [], "the phone adds its own running session");

  await phone(T0 + HOUR, { action: "pause", id: A });
  assert.deepEqual(await today(T0 + 2 * HOUR), [[T0, T0 + HOUR]]);
  await phone(T0 + 2 * HOUR, { action: "resume", id: A });
  assert.deepEqual(await today(T0 + 3 * HOUR), [[T0, T0 + HOUR], [T0 + 2 * HOUR, T0 + 3 * HOUR]]);

  // Nothing has closed these sessions at their limit yet.
  assert.deepEqual(await today(T0 + CAP + HOUR), [[T0, T0 + HOUR], [T0 + 2 * HOUR, T0 + CAP]]);
  assert.deepEqual(await today(T0 + CAP + HOUR, "bob"), [[T0 + HOUR / 2, T0 + HOUR / 2 + CAP]]);

  const queries = recordQueries(t, env.DB);
  await today(T0 + 3 * HOUR);
  assert.equal(queries.length, 1);
  const plan = queryPlan(sqlite, queries[0]);
  assert.match(plan, /COVERING INDEX idx_sessions_user_end \(user_id=\? AND end_utc>\?\)/);
  assert.match(plan, /SEARCH mobile_session USING INDEX mobile_session_active \(user_id=\?\)/);
});

test("the phone's reply carries the day on every device when it names its midnight", async (t) => {
  const { env, sqlite, start, stop } = fixture(t);
  sqlite.exec(`INSERT INTO sessions(id,user_id,start_utc,end_utc,start_reason,end_reason)
    VALUES('laptop','alice','2026-08-31T23:00:00.000Z','2026-09-01T07:00:00.000Z','unlock','lock')`);
  await start(T0);
  await stop(T0 + HOUR);
  const midnight = Date.parse("2026-09-01T00:00:00Z");
  const get = async (query) => (await handleMobileSessions(
    new Request("https://clocked.test/mobile/sessions" + query), env, "alice", T0 + 2 * HOUR)).json();
  assert.deepEqual((await get("?since=" + midnight)).today, [[midnight, midnight + 7 * HOUR], [T0, T0 + HOUR]]);
  for (const query of ["", "?since=" + (T0 + 3 * HOUR), "?since=soon"]) {
    const body = await get(query);
    assert.equal(body.today, undefined);
    assert.equal(body.sessions.length, 1);
  }
});
