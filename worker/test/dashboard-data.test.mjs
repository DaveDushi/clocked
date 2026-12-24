import { getTracking, handleTracking } from "../.tmp-test/tracking.js";
import assert from "node:assert/strict";
import { test } from "node:test";
import { buildTimesheet } from "../.tmp-test/report.js";
import { breakStats, median, teamBreakStats } from "../.tmp-test/break-stats.js";
import { handleManualSession } from "../.tmp-test/manual-session.js";
import { handleIngest } from "../.tmp-test/ingest.js";
import { buildTeamOverview, parseSelection, sendTeamTimesheets } from "../.tmp-test/team-overview.js";
import { testDatabase } from "./helpers/database.mjs";
import { buildTeamReport } from "../.tmp-test/email.js";
import { read, utils } from "xlsx";

function fixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  const user = sqlite.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES (?, ?, ?, 1, 1, 1)");
  for (const id of ["alice", "bob", "carol", "outsider"]) user.run(id, id[0].toUpperCase() + id.slice(1), id + "@example.test");
  sqlite.exec(`INSERT INTO organization (id, name, slug, createdAt) VALUES ('team', 'Team', 'team', 1), ('other', 'Other', 'other', 1);
    INSERT INTO member (id, organizationId, userId, role, createdAt) VALUES
      ('m1', 'team', 'alice', 'owner', 1), ('m2', 'team', 'bob', 'member', 2), ('m3', 'team', 'carol', 'member', 3),
      ('m4', 'other', 'outsider', 'owner', 4);`);
  const insert = sqlite.prepare(`INSERT INTO sessions (id, user_id, start_utc, end_utc, timezone, start_reason, end_reason)
    VALUES (?, ?, ?, ?, ?, ?, ?)`);
  const emails = [];
  return {
    sqlite,
    emails,
    env: {
      DB, REPORT_TZ: "UTC", MAIL_FROM: "reports@example.test", EMAIL_PROVIDER: "cloudflare",
      EMAIL: { async send(message) { emails.push(message); return { messageId: String(emails.length) }; } },
    },
    session(id, userId, start, end, endReason = "lock", timezone = "UTC", startReason = "unlock") {
      insert.run(id, userId, start, end, timezone, startReason, endReason);
    },
  };
}

const request = (method, body) => new Request("https://clocked.test/api/manual-session", {
  method, headers: { "content-type": "application/json" }, body: JSON.stringify(body),
});
const url = new URL("https://clocked.test/api/manual-session");

test("breaks are gaps between merged sessions on one local day, labelled by the recorded clock-out", async (t) => {
  const { env, session } = fixture(t);
  session("laptop", "alice", "2026-09-01T09:00:00Z", "2026-09-01T11:00:00Z", "idle");
  session("desktop", "alice", "2026-09-01T10:30:00Z", "2026-09-01T12:00:00Z", "suspend");
  session("after-lunch", "alice", "2026-09-01T12:45:00Z", "2026-09-01T15:00:00Z", "manual");
  session("blip", "alice", "2026-09-01T15:01:00Z", "2026-09-01T16:00:00Z", "quit");
  session("late", "alice", "2026-09-01T16:30:00Z", "2026-09-01T23:30:00Z", "weird_reason");
  // Overnight: the gap from 23:30 to the next morning is not a break.
  session("overnight", "alice", "2026-09-02T01:00:00Z", "2026-09-02T02:00:00Z", "lock");
  session("zero-break", "alice", "2026-09-03T09:00:00Z", "2026-09-03T17:00:00Z", "lock");
  const { recordedDays, report } = await buildTimesheet({ scope: { kind: "personal" }, env, period: "2026-09", userId: "alice" });
  assert.equal(report.activeDays, 3);
  assert.deepEqual(recordedDays.map(({ date, minutes, start, end, breakMinutes }) => ({ date, minutes, start, end, breakMinutes })), [
    { date: "2026-09-01", minutes: 13 * 60 + 14, start: "09:00", end: "23:30", breakMinutes: 75 },
    { date: "2026-09-02", minutes: 60, start: "01:00", end: "02:00", breakMinutes: 0 },
    { date: "2026-09-03", minutes: 480, start: "09:00", end: "17:00", breakMinutes: 0 },
  ]);
  // The overlap ends with the desktop session (suspend); the one-minute blip is not a break.
  assert.deepEqual(recordedDays[0].breaks, [
    { start: "12:00", end: "12:45", minutes: 45, cause: "suspend" },
    { start: "16:00", end: "16:30", minutes: 30, cause: "quit" },
  ]);
  assert.equal(breakStats(recordedDays).breakCount, 2);
});

test("cross-midnight sessions split by local date and an unrecorded reason stays unknown", async (t) => {
  const { env, session } = fixture(t);
  session("evening", "alice", "2026-09-10T20:00:00Z", "2026-09-11T01:00:00Z", null, "Europe/Berlin");
  session("morning", "alice", "2026-09-11T03:00:00Z", "2026-09-11T04:00:00Z", "lock", "Europe/Berlin");
  const { recordedDays } = await buildTimesheet({ scope: { kind: "personal" }, env, period: "2026-09", userId: "alice" });
  assert.deepEqual(recordedDays.map(({ date, minutes, breaks }) => ({ date, minutes, breaks })), [
    { date: "2026-09-10", minutes: 120, breaks: [] },
    { date: "2026-09-11", minutes: 240, breaks: [{ start: "03:00", end: "05:00", minutes: 120, cause: "unknown" }] },
  ]);
});

test("stats are normalized per recorded day and empty months do not produce NaN", () => {
  const empty = breakStats([]);
  assert.deepEqual(empty, { workedMinutes: 0, breakMinutes: 0, breakCount: 0, recordedDays: 0, avgBreakMinutes: 0, breaksPerDay: 0 });
  const long = breakStats([
    { minutes: 400, breakMinutes: 30, breaks: [{}] },
    { minutes: 400, breakMinutes: 0, breaks: [] },
    { minutes: 400, breakMinutes: 60, breaks: [{}, {}] },
    { minutes: 400, breakMinutes: 30, breaks: [{}] },
  ]);
  const short = breakStats([{ minutes: 300, breakMinutes: 45, breaks: [{}, {}, {}] }]);
  assert.equal(long.avgBreakMinutes, 30);
  assert.equal(long.breaksPerDay, 1);
  assert.equal(short.avgBreakMinutes, 45);
  assert.equal(short.breaksPerDay, 3);
  const { team, median: reference } = teamBreakStats([long, short, empty]);
  assert.equal(team.recordedDays, 5);
  assert.equal(team.avgBreakMinutes, 33);
  assert.equal(team.breaksPerDay, 7 / 5);
  assert.deepEqual(reference, { avgBreakMinutes: 37.5, breaksPerDay: 2, members: 2 });
  assert.equal(median([]), null);
  assert.deepEqual(teamBreakStats([]).median, { avgBreakMinutes: null, breaksPerDay: null, members: 0 });
});

test("editing a session replaces the chosen session, records who edited it and survives desktop re-sync", async (t) => {
  const { env, session, sqlite } = fixture(t);
  session("recorded-0001", "bob", "2026-09-04T09:00:00Z", "2026-09-04T12:00:00Z", "idle", "Europe/Berlin");
  session("untouched-001", "bob", "2026-09-04T13:00:00Z", "2026-09-04T15:00:00Z", "lock", "Europe/Berlin");
  const edited = await handleManualSession(request("PATCH", { id: "recorded-0001", date: "2026-09-04", start: "10:30", end: "13:45" }), url, env, "bob", "alice", "UTC", { kind: "personal" });
  assert.equal(edited.status, 200);
  const { id } = await edited.json();
  const rows = sqlite.prepare("SELECT id, start_utc, end_utc, start_reason, timezone, edited_by, replaces_id FROM sessions WHERE user_id = 'bob' ORDER BY start_utc").all();
  assert.deepEqual(rows.map((row) => ({ ...row })), [
    { id, start_utc: "2026-09-04T08:30:00.000Z", end_utc: "2026-09-04T11:45:00.000Z", start_reason: "manual", timezone: "Europe/Berlin", edited_by: "alice", replaces_id: "recorded-0001" },
    { id: "untouched-001", start_utc: "2026-09-04T13:00:00Z", end_utc: "2026-09-04T15:00:00Z", start_reason: "unlock", timezone: "Europe/Berlin", edited_by: null, replaces_id: null },
  ]);
  const { sessions, recordedDays } = await buildTimesheet({ scope: { kind: "personal" }, env, period: "2026-09", userId: "bob" });
  assert.deepEqual(sessions.map(({ start, end, entry, editor }) => ({ start, end, entry, editor })), [
    { start: "10:30", end: "13:45", entry: "edited", editor: "other" },
    { start: "15:00", end: "17:00", entry: null, editor: null },
  ]);
  assert.deepEqual(recordedDays[0].breaks, [{ start: "13:45", end: "15:00", minutes: 75, cause: "entry" }]);

  // A desktop upload of the replaced id is accepted but not restored.
  const resync = await handleIngest(new Request("https://clocked.test/sessions", { method: "POST", body: JSON.stringify({ sessions: [
    { id: "recorded-0001", start_utc: "2026-09-04T09:00:00Z", end_utc: "2026-09-04T12:00:00Z", start_reason: "unlock", end_reason: "idle" },
  ] }) }), env, "bob");
  assert.deepEqual((await resync.json()).accepted, ["recorded-0001"]);
  assert.equal(sqlite.prepare("SELECT COUNT(*) AS n FROM sessions WHERE id = 'recorded-0001'").get().n, 0);

  // Editing the edit keeps pointing at the original recorded session.
  await handleManualSession(request("PATCH", { id, date: "2026-09-04", start: "10:00", end: "13:45" }), url, env, "bob", "bob", "UTC", { kind: "personal" });
  const again = sqlite.prepare("SELECT edited_by, replaces_id FROM sessions WHERE user_id = 'bob' AND start_reason = 'manual'").get();
  assert.deepEqual({ ...again }, { edited_by: "bob", replaces_id: "recorded-0001" });
});

test("session edits validate times, keep cross-midnight sessions whole and never touch other accounts", async (t) => {
  const { env, session, sqlite } = fixture(t);
  session("night-shift-1", "bob", "2026-09-04T20:00:00Z", "2026-09-05T02:00:00Z");
  session("alice-only-01", "alice", "2026-09-04T09:00:00Z", "2026-09-04T10:00:00Z");
  const patch = (body, owner = "bob") => handleManualSession(request("PATCH", body), url, env, owner, "alice", "UTC", { kind: "personal" });
  assert.equal((await patch({ id: "alice-only-01", date: "2026-09-04", start: "09:00", end: "11:00" })).status, 404);
  assert.equal((await patch({ id: "night-shift-1", date: "2026-09-04", start: "22:00", end: "21:00" })).status, 400);
  assert.equal((await patch({ id: "night-shift-1", date: "2026-09-04", start: "20:00", end: "21:00", overnight: true })).status, 400);
  assert.equal((await patch({ id: "night-shift-1", date: "2026-02-30", start: "20:00", end: "21:00" })).status, 400);
  assert.equal((await patch({ id: "night-shift-1", date: "2026-09-04", start: "21:00", end: "03:00", overnight: true })).status, 200);
  const { sessions, report } = await buildTimesheet({ scope: { kind: "personal" }, env, period: "2026-09", userId: "bob" });
  assert.deepEqual(sessions.map(({ date, start, end }) => ({ date, start, end })), [
    { date: "2026-09-04", start: "21:00", end: "00:00" },
    { date: "2026-09-05", start: "00:00", end: "03:00" },
  ]);
  assert.equal(sessions[0].sessionStartUtc, "2026-09-04T21:00:00.000Z");
  assert.equal(sessions[1].sessionEndUtc, "2026-09-05T03:00:00.000Z");
  assert.equal(report.totalMinutes, 360);
  assert.equal(sqlite.prepare("SELECT COUNT(*) AS n FROM sessions WHERE user_id = 'alice'").get().n, 1);

  const added = await handleManualSession(request("POST", { date: "2026-09-06", start: "08:00", end: "09:30" }), url, env, "bob", "alice", "UTC", { kind: "personal" });
  assert.equal(added.status, 200);
  const entry = sqlite.prepare("SELECT edited_by, replaces_id, start_reason FROM sessions WHERE start_utc = '2026-09-06T08:00:00.000Z'").get();
  assert.deepEqual({ ...entry }, { edited_by: "alice", replaces_id: null, start_reason: "manual" });
});

test("team overview reports every member once, only from that team, with recorded-day rates", async (t) => {
  const { env, session } = fixture(t);
  session("a1", "alice", "2026-09-01T09:00:00Z", "2026-09-01T12:00:00Z", "idle");
  session("a2", "alice", "2026-09-01T12:30:00Z", "2026-09-01T17:00:00Z");
  session("b1", "bob", "2026-09-02T09:00:00Z", "2026-09-02T17:00:00Z");
  session("o1", "outsider", "2026-09-02T09:00:00Z", "2026-09-02T17:00:00Z");
  await handleManualSession(request("POST", { date: "2026-09-03", start: "09:00", end: "10:00" }), url, env, "bob", "alice", "UTC", { kind: "personal" });
  const overview = await buildTeamOverview(env, "team", "2026-09", "UTC", new Date("2026-10-19T12:00:00Z"));
  assert.equal(overview.today, "2026-10-19");
  assert.deepEqual(overview.members.map(({ id, role, stats, enteredSessions }) => ({ id, role, days: stats.recordedDays, worked: stats.workedMinutes, avg: stats.avgBreakMinutes, enteredSessions })), [
    { id: "alice", role: "owner", days: 1, worked: 450, avg: 30, enteredSessions: 0 },
    { id: "bob", role: "member", days: 2, worked: 540, avg: 0, enteredSessions: 1 },
    { id: "carol", role: "member", days: 0, worked: 0, avg: 0, enteredSessions: 0 },
  ]);
  assert.deepEqual(overview.members[0].days, [
    { date: "2026-09-01", minutes: 450, start: "09:00", end: "17:00", breakMinutes: 30, breakCount: 1 },
  ]);
  assert.equal(overview.team.recordedDays, 3);
  assert.equal(overview.team.avgBreakMinutes, 10);
  assert.deepEqual(overview.median, { avgBreakMinutes: 15, breaksPerDay: 0.5, members: 2 });
});

test("bulk send emails exactly the reviewed members to the team recipients and refuses outsiders", async (t) => {
  const { env, session, emails, sqlite } = fixture(t);
  session("a1", "alice", "2026-09-01T09:00:00Z", "2026-09-01T12:00:00Z");
  sqlite.exec("INSERT INTO org_settings (organizationId, mail_to) VALUES ('team', 'payroll@example.test')");
  assert.equal(parseSelection([]), null);
  assert.equal(parseSelection(["alice", "alice"]), null);
  assert.equal(parseSelection("alice"), null);
  assert.deepEqual(parseSelection(["alice", "bob"]), ["alice", "bob"]);

  const refused = await sendTeamTimesheets(env, "team", "2026-09", ["alice", "outsider"]);
  assert.deepEqual(refused, { ok: false, status: 403, error: "selection includes someone outside your team" });
  assert.equal(emails.length, 0);

  const sent = await sendTeamTimesheets(env, "team", "2026-09", ["alice", "carol"]);
  assert.deepEqual(sent, { ok: true, period: "2026-09", recipients: ["payroll@example.test"],
    results: [{ userId: "alice", ok: true }, { userId: "carol", ok: true }] });
  assert.equal(emails.length, 1);
  assert.ok(emails.every((message) => message.to.length === 1 && message.to[0] === "payroll@example.test"));
  assert.equal(emails[0].attachments.length, 1);
  assert.equal(emails[0].attachments[0].filename, "clocked-2026-09-1-Alice.csv");
  assert.match(emails[0].text, /Alice <alice@example.test>: 3:00/);
  assert.match(emails[0].text, /Carol <carol@example.test>: 0:00 - No sessions recorded/);
  assert.doesNotMatch(emails[0].text, /Bob|outsider/);
});

test("ten selected members produce one email with ten unique named CSVs", async (t) => {
  const { env, session, emails, sqlite } = fixture(t);
  const ids = ["alice", "bob"];
  for (let i = 0; i < 8; i++) {
    const id = `extra-${i}`;
    ids.push(id);
    sqlite.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES (?, ?, ?, 1, 1, 1)")
      .run(id, "Jörg <Payroll>", `${id}@example.test`);
    sqlite.prepare("INSERT INTO member (id, organizationId, userId, role, createdAt) VALUES (?, 'team', ?, 'member', 1)").run(id, id);
  }
  ids.forEach((id) => session(`s-${id}`, id, "2026-09-01T09:00:00Z", "2026-09-01T10:00:00Z"));
  assert.equal((await sendTeamTimesheets(env, "team", "2026-09", ids)).ok, true);
  assert.equal(emails.length, 1);
  assert.equal(emails[0].attachments.length, 10);
  assert.equal(new Set(emails[0].attachments.map((a) => a.filename)).size, 10);
  assert.match(emails[0].html, /Jörg &lt;Payroll&gt;/);
  assert.doesNotMatch(emails[0].html, /Jörg <Payroll>/);
  for (const attachment of emails[0].attachments) {
    assert.match(Buffer.from(attachment.content).toString("utf8"), /Total,1:00/);
    assert.doesNotMatch(attachment.filename, /[<>/\\]/);
  }
});

test("bulk send falls back to the managers when no team recipient is saved", async (t) => {
  const { env, emails } = fixture(t);
  const sent = await sendTeamTimesheets(env, "team", "2026-09", ["bob"]);
  assert.equal(sent.ok, true);
  assert.deepEqual(emails[0].to, ["alice@example.test"]);
});

test("workbook format previews and sends a summary plus one sheet per selected employee", async (t) => {
  const { env, session, emails, sqlite } = fixture(t);
  sqlite.exec("INSERT INTO org_settings (organizationId, mail_to, report_format) VALUES ('team', 'payroll@example.test', 'workbook')");
  sqlite.exec(`UPDATE user SET name='Doe, "Alice"' WHERE id='alice'; UPDATE user SET name='=dangerous' WHERE id='bob'`);
  session("a", "alice", "2026-09-01T09:00:00Z", "2026-09-01T10:00:00Z");
  session("b", "bob", "2026-09-01T09:00:00Z", "2026-09-01T11:00:00Z");
  const preview = await buildTeamReport(env, "2026-09", {
    force: true, userIds: ["alice", "bob", "carol"], to: [], timezone: "UTC", organizationId: "team",
  });
  assert.equal(preview.ok, true);
  assert.equal(emails.length, 0);
  const book = read(preview.message.attachments[0].content, { type: "array", cellNF: true });
  assert.deepEqual(book.SheetNames, ['Summary', 'Doe, "Alice"', '=dangerous', 'Carol']);
  const summary = utils.sheet_to_json(book.Sheets.Summary, { header: 1, raw: false });
  assert.deepEqual(summary[4], ['Doe, "Alice"', 'alice@example.test', '1:00', '1', '0:00', '0:00', 'Recorded']);
  assert.deepEqual(summary[6], ['Carol', 'carol@example.test', '0:00', '0', '0:00', '0:00', 'No sessions recorded']);
  assert.equal(book.Sheets.Summary.C8.f, 'SUM(C5:C7)');
  assert.equal(summary[7][2], '3:00');
  assert.equal(book.Sheets['=dangerous'].A1.t, 's');
  assert.equal(book.Sheets['=dangerous'].A1.f, undefined);
  assert.deepEqual(preview.previewFiles[0].sheets.map((s) => s.name), book.SheetNames);
  assert.equal((await sendTeamTimesheets(env, "team", "2026-09", ["alice", "bob", "carol"])).ok, true);
  assert.equal(emails.length, 1);
  assert.equal(emails[0].attachments.length, 1);
  assert.equal(emails[0].attachments[0].filename, "clocked-2026-09-team.xlsx");
  assert.equal(emails[0].attachments[0].type, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet");
  const sent = read(emails[0].attachments[0].content, { type: "array" });
  assert.deepEqual(utils.sheet_to_json(sent.Sheets.Summary, { header: 1, raw: false }), summary);
});

test("an entirely empty team still has a summary and every selected employee tab", async (t) => {
  const { env, emails, sqlite } = fixture(t);
  sqlite.exec("INSERT INTO org_settings (organizationId, report_format) VALUES ('team', 'workbook')");
  assert.equal((await sendTeamTimesheets(env, "team", "2026-09", ["alice", "bob"])).ok, true);
  assert.equal(emails.length, 1);
  const book = read(emails[0].attachments[0].content, { type: "array" });
  assert.deepEqual(book.SheetNames, ['Summary', 'Alice', 'Bob']);
  assert.equal(book.Sheets.Alice.A6.v, 'No sessions recorded');
  assert.equal(book.Sheets.Summary.C7.v, 0);
});


test("manager tracking persists, requires a device and cannot be changed by a worker", async (t) => {
  const { env, sqlite } = fixture(t);
  assert.deepEqual(await getTracking(env, "alice"), { enabled: true, status: "no_device" });
  sqlite.exec("INSERT INTO api_token (token, userId, createdAt, id, name) VALUES ('test-token', 'alice', '2026-01-01', 'device', 'Laptop')");
  assert.equal((await getTracking(env, "alice")).status, "no_device");
  sqlite.exec("INSERT INTO settings (key, value) VALUES ('device:device:connected', '1')");
  assert.equal((await getTracking(env, "alice")).status, "tracking");
  const request = (enabled) => new Request("https://clocked.test/api/tracking", { method: "POST", body: JSON.stringify({ enabled }) });
  assert.equal((await handleTracking(request(false), env, "bob")).status, 403);
  assert.equal((await handleTracking(request("false"), env, "alice")).status, 400);
  assert.equal((await handleTracking(request(false), env, "alice")).status, 200);
  assert.deepEqual(await getTracking(env, "alice"), { enabled: false, status: "disabled" });
  let overview = await buildTeamOverview(env, "team", "2026-09", "UTC");
  assert.equal(overview.members.find(m => m.id === "alice").tracking, "disabled");
  assert.equal(overview.members.find(m => m.id === "bob").tracking, "no_device");
  await handleTracking(request(true), env, "alice");
  assert.equal((await getTracking(env, "alice")).status, "tracking");
  sqlite.exec("DELETE FROM api_token WHERE userId = 'alice'");
  assert.equal((await getTracking(env, "alice")).status, "no_device");
});

test("Tzav 8 counts scheduled days once alongside work, including duty-only team reports", async (t) => {
  const { env, session, sqlite } = fixture(t);
  const { handleDuty } = await import("../.tmp-test/tzav8.js");
  sqlite.exec("INSERT INTO settings (key,value) VALUES ('org:team:tzav8','1')");
  const save = (start, end, user = "bob", method = "POST") =>
    handleDuty(request(method, { start, end }), env, user);
  sqlite.exec(`INSERT INTO org_settings (organizationId, mail_to, report_format) VALUES ('team', 'payroll@example.test', 'workbook');
    INSERT INTO member_working_hours VALUES ('m2', '{"mode":"scheduled","days":[7,1,2,3,4],"start":"09:00","end":"17:00"}')`);
  assert.equal((await save("2026-02-30", "2026-03-02")).status, 400);
  assert.equal((await save("2026-09-05", "2026-09-03")).status, 400);
  await save("2026-09-03", "2026-09-07");
  await save("2026-09-06", "2026-09-06");
  await save("2026-09-03", "2026-09-07", "alice", "DELETE");
  await save("2026-08-31", "2026-09-01", "carol");
  session("work", "bob", "2026-09-06T10:00:00Z", "2026-09-06T12:00:00Z");
  const options = { env, userId: "bob", period: "2026-09", scope: { kind: "personal" } };
  const { report, csv } = await buildTimesheet(options);
  assert.deepEqual(report.tzav8, ["2026-09-03", "2026-09-06", "2026-09-07"]);
  assert.equal(report.totalMinutes, 120);
  assert.equal(report.activeDays, 1);
  assert.doesNotMatch(csv, /September 4, 2026/);
  assert.equal(report.days[5].tzav8, true);
  const weekly = await buildTimesheet({ ...options, period: "2026-08-31", scope: { kind: "team", since: "2026-09-05T00:00:00Z" } });
  assert.deepEqual(weekly.report.tzav8, ["2026-09-06"]);
  assert.match(csv, /September 3, 2026",Tzav 8,,,,1/);
  assert.match(csv, /September 6, 2026",10:00,12:00,,2:00,1/);
  assert.match(csv, /Total,2:00,3/);
  const team = await buildTeamOverview(env, "team", "2026-09", "UTC");
  assert.deepEqual(team.members.find(m => m.id === "bob").tzav8, report.tzav8);
  assert.deepEqual(team.members.find(m => m.id === "carol").tzav8, ["2026-09-01"]);
  const preview = await buildTeamReport(env, "2026-09", {
    force: true, userIds: ["bob", "carol"], to: [], timezone: "UTC", organizationId: "team",
  });
  const book = read(preview.message.attachments[0].content, { type: "array" });
  assert.equal(book.Sheets.Summary.H7.v, 4);
  assert.equal(book.Sheets.Carol.F6.v, 1);
  await save("2026-09-03", "2026-09-07", "bob", "DELETE");
  assert.deepEqual((await buildTimesheet(options)).report.tzav8, ["2026-09-06"]);
});

test("managers opt into Tzav 8 and only the worker and current team managers can fetch payroll files", async t => {
  const { env, sqlite, emails } = fixture(t);
  const { handleDuty } = await import("../.tmp-test/tzav8.js");
  const { handleDocument } = await import("../.tmp-test/tzav8-documents.js");
  const { handleWorkerPermissions } = await import("../.tmp-test/worker-permissions.js");
  const { buildAndSendReport } = await import("../.tmp-test/email.js");
  sqlite.exec(`UPDATE organization SET metadata = '{"plan":"team"}';
    INSERT INTO org_settings (organizationId, mail_to, report_format) VALUES ('team', 'payroll@example.test', 'workbook')`);
  const toggle = (actor, enabled) => handleWorkerPermissions(new Request("https://example.test/?organizationId=team", {
    method: "POST", body: JSON.stringify({ permission: "none", tzav8Enabled: enabled }),
  }), env, actor);
  const dates = { start: "2026-09-01", end: "2026-09-03" };
  const save = () => handleDuty(request("POST", dates), env, "bob");
  assert.equal((await save()).status, 403);
  assert.equal((await toggle("bob", true)).status, 403);
  assert.equal((await toggle("alice", true)).status, 200);
  assert.equal((await save()).status, 200);
  const data = Buffer.concat([Buffer.from("%PDF-1.7"), Buffer.alloc(540000, 255)]);
  const upload = (actor, kind, bytes = data) => handleDocument(new Request("https://example.test/?" +
    new URLSearchParams({ ...dates, kind, name: "service.pdf" }), {
      method: "POST", body: bytes, headers: { "content-length": String(bytes.length) },
    }), env, actor);
  assert.equal((await upload("carol", "notice")).status, 404);
  assert.equal((await upload("bob", "notice", Buffer.from("fake"))).status, 400);
  const { id } = await (await upload("bob", "notice")).json();
  const second = await (await upload("bob", "completion")).json();
  assert.equal((await upload("bob", "callup")).status, 201);
  const file = (actor, method = "GET", key = id) => handleDocument(new Request("https://example.test/?id=" + key, { method }), env, actor);
  for (const actor of ["bob", "alice"]) assert.deepEqual(Buffer.from(await (await file(actor)).arrayBuffer()), data);
  for (const actor of ["carol", "outsider"]) assert.equal((await file(actor)).status, 404);
  await file("alice", "DELETE");
  const team = await buildTeamOverview(env, "team", "2026-09", "UTC");
  assert.deepEqual(team.members.find(m => m.id === "bob").documents.map(d => d.kind).sort(), ["callup", "completion", "notice"]);
  const options = { force: true, userIds: ["bob"], to: ["payroll@example.test"], timezone: "UTC", organizationId: "team" };
  const preview = await buildTeamReport(env, "2026-09", options);
  assert.equal(preview.previewFiles.length, 4);
  assert.equal(preview.message.attachments.length, 4);
  assert.match(preview.message.attachments[1].filename, /-callup-/);
  assert.deepEqual(Buffer.from(preview.message.attachments[1].content), data);
  assert.equal((await buildTeamReport(env, "2026-10", options)).message.attachments.length, 1);
  await buildAndSendReport(env, "2026-09", { ...options, userId: "bob" });
  assert.equal(emails[0].attachments.length, 4);
  await toggle("alice", false);
  assert.equal((await file("alice")).status, 404);
  assert.equal((await buildTeamReport(env, "2026-09", options)).message.attachments.length, 1);
  await toggle("alice", true);
  await file("bob", "DELETE", second.id);
  assert.equal((await file("bob", "GET", second.id)).status, 404);
  sqlite.exec("DELETE FROM member WHERE userId='bob'");
  assert.equal((await file("alice")).status, 404);
  assert.equal((await file("bob")).status, 200);
  sqlite.exec("DELETE FROM tzav8 WHERE user_id='bob'");
  assert.equal(sqlite.prepare("SELECT COUNT(*) AS n FROM tzav8_part").get().n, 0);
});
