import assert from "node:assert/strict";
import { test } from "node:test";
import { buildTeamOverview, sendTeamTimesheets } from "../.tmp-test/team-overview.js";
import { recordSent } from "../.tmp-test/sent-log.js";
import { queryPlan, recordQueries, testDatabase } from "./helpers/database.mjs";

// Thursday 1 October 2026: the week began in September.
const now = new Date("2026-10-01T15:00:00Z");
function fixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  sqlite.exec("INSERT INTO organization (id,name,slug,metadata,createdAt) VALUES ('team','Team','team','{\"plan\":\"team\"}',1), ('other','Other','other','{\"plan\":\"team\"}',1);");
  for (const id of ["ana", "ben", "cy"]) {
    sqlite.prepare("INSERT INTO user (id,name,email,emailVerified,createdAt,updatedAt) VALUES (?,?,?,1,1,1)").run(id, id, id + "@example.test");
    sqlite.prepare("INSERT INTO member (id,organizationId,userId,role,createdAt) VALUES (?,'team',?,'member',1)").run("m-" + id, id);
  }
  let next = 0;
  const session = (user, start, end, editedBy = null, replaces = null) => sqlite.prepare("INSERT INTO sessions (id,user_id,start_utc,end_utc,timezone,edited_by,replaces_id) VALUES (?,?,?,?,'UTC',?,?)")
    .run("session-" + next++, user, start, end, editedBy, replaces);
  const messages = [];
  const env = { DB, REPORT_TZ: "UTC", MAIL_FROM: "reports@example.test", EMAIL_PROVIDER: "cloudflare",
    EMAIL: { async send(message) { messages.push(message); return { messageId: "ok" }; } } };
  const overview = async (period, timezone = "UTC") => {
    const result = await buildTeamOverview(env, "team", period, timezone, now);
    return { ...result, by: Object.fromEntries(result.members.map((member) => [member.id, member])) };
  };
  return { env, sqlite, session, messages, overview };
}
const enroll = (sqlite, user, changes) => {
  sqlite.prepare("DELETE FROM work_change WHERE user_id=?").run(user);
  for (const [at, org, initial] of changes) sqlite.prepare("INSERT INTO work_change (user_id,at_ms,org,initial) VALUES (?,?,?,?)").run(user, Date.parse(at), org, initial);
};

test("week totals begin on Monday, even in the previous month, and only show for the current month", async (t) => {
  const h = fixture(t);
  enroll(h.sqlite, "ana", [["2026-01-01T00:00:00Z", "team", 1]]);
  h.session("ana", "2026-09-27T09:00:00Z", "2026-09-27T12:00:00Z");
  h.session("ana", "2026-09-28T09:00:00Z", "2026-09-28T11:00:00Z");
  h.session("ana", "2026-10-01T09:00:00Z", "2026-10-01T10:00:00Z");
  const current = await h.overview("2026-10");
  assert.equal(current.today, "2026-10-01");
  assert.equal(current.by.ana.weekMinutes, 180);
  assert.equal(current.by.ana.stats.workedMinutes, 60);
  assert.deepEqual(current.by.ana.days.map((day) => day.date), ["2026-10-01"]);
  const past = await h.overview("2026-09");
  assert.equal("weekMinutes" in past.by.ana, false);
  assert.equal(past.by.ana.stats.workedMinutes, 300);
});

test("last recorded looks past the selected month and uses the team's timezone", async (t) => {
  const h = fixture(t);
  for (const id of ["ana", "ben"]) enroll(h.sqlite, id, [["2026-01-01T00:00:00Z", "team", 1]]);
  h.session("ana", "2026-08-03T09:00:00Z", "2026-08-03T12:00:00Z");
  h.session("ana", "2026-09-28T20:00:00Z", "2026-09-28T23:30:00Z");
  h.session("ben", "2026-09-29T20:00:00Z", "2026-09-30T00:00:00Z");
  const utc = await h.overview("2026-08");
  assert.equal(utc.by.ana.lastRecorded, "2026-09-28");
  assert.equal(utc.by.ben.lastRecorded, "2026-09-29", "ending at midnight belongs to the day before");
  assert.equal(utc.by.cy.lastRecorded, null);
  assert.equal((await h.overview("2026-08", "Asia/Tokyo")).by.ana.lastRecorded, "2026-09-29");
});

test("time recorded for another team never moves since, last recorded or the totals", async (t) => {
  const h = fixture(t);
  enroll(h.sqlite, "ana", [["2026-09-10T00:00:00Z", "team", 1], ["2026-09-20T00:00:00Z", "other", 0]]);
  h.session("ana", "2026-09-08T09:00:00Z", "2026-09-08T17:00:00Z");
  h.session("ana", "2026-09-15T09:00:00Z", "2026-09-15T11:00:00Z");
  h.session("ana", "2026-09-29T09:00:00Z", "2026-09-29T17:00:00Z");
  const { ana } = (await h.overview("2026-09")).by;
  assert.equal(ana.since, "2026-09-10");
  assert.equal(ana.lastRecorded, "2026-09-15");
  assert.equal(ana.stats.workedMinutes, 120);
  assert.ok(ana.vacation.every((date) => date >= "2026-09-10"));
});

test("vacation lists weekdays without time since joining, and nothing for people without a report", async (t) => {
  const h = fixture(t);
  enroll(h.sqlite, "ana", [["2026-09-21T00:00:00Z", "team", 1]]);
  for (const date of ["21", "23", "24", "25", "28", "30"]) h.session("ana", `2026-09-${date}T09:00:00Z`, `2026-09-${date}T17:00:00Z`);
  const { ana, cy } = (await h.overview("2026-09")).by;
  assert.deepEqual(ana.vacation, ["2026-09-22", "2026-09-29"]);
  assert.deepEqual(cy.vacation, []);
});

test("long sessions reach the overview until a manager saves them", async (t) => {
  const h = fixture(t);
  enroll(h.sqlite, "ana", [["2026-01-01T00:00:00Z", "team", 1]]);
  h.session("ana", "2026-09-01T18:00:00Z", "2026-09-02T10:00:00Z");
  h.session("ana", "2026-09-03T09:00:00Z", "2026-09-03T17:00:00Z");
  const flags = async () => (await h.overview("2026-09")).by.ana.days.map((day) => [day.date, day.longSessionMinutes]);
  assert.deepEqual(await flags(), [["2026-09-01", 960], ["2026-09-02", 960], ["2026-09-03", undefined]]);
  h.sqlite.exec("UPDATE sessions SET edited_by='ana'");
  assert.equal((await flags())[0][1], 960);
  h.sqlite.exec("UPDATE sessions SET edited_by='ben'");
  assert.ok((await flags()).every(([, minutes]) => minutes === undefined));
});

test("sent times are recorded for the people in the email, in that period and team only", async (t) => {
  const h = fixture(t);
  enroll(h.sqlite, "ana", [["2026-01-01T00:00:00Z", "team", 1]]);
  h.session("ana", "2026-09-01T09:00:00Z", "2026-09-01T17:00:00Z");
  h.sqlite.exec("UPDATE member SET role='owner' WHERE id='m-ben'");
  await recordSent(h.env, { kind: "team", id: "other" }, "2026-09", ["cy"]);
  assert.deepEqual((await h.overview("2026-09")).sent, {});
  const result = await sendTeamTimesheets(h.env, "team", "2026-09", ["ana"]);
  assert.equal(result.ok, true);
  assert.ok(result.results.every((entry) => entry.ok));
  assert.equal(h.messages.length, 1);
  const { sent } = await h.overview("2026-09");
  assert.deepEqual(Object.keys(sent), ["ana"]);
  assert.ok(Number.isFinite(Date.parse(sent.ana)));
  assert.deepEqual((await h.overview("2026-08")).sent, {});
  h.env.EMAIL.send = async () => { throw new Error("rejected"); };
  const before = sent.ana;
  await sendTeamTimesheets(h.env, "team", "2026-09", ["ana"]);
  assert.equal((await h.overview("2026-09")).sent.ana, before, "a failed email does not count as sent");
});

test("last recorded ignores time added by hand and counts recordings that were edited", async (t) => {
  const h = fixture(t);
  for (const id of ["ana", "ben", "cy"]) enroll(h.sqlite, id, [["2026-01-01T00:00:00Z", "team", 1]]);
  h.session("ana", "2026-09-21T09:00:00Z", "2026-09-21T17:00:00Z");
  h.session("ana", "2026-09-28T09:00:00Z", "2026-09-28T17:00:00Z", "ana");
  h.session("ben", "2026-09-25T09:00:00Z", "2026-09-25T17:00:00Z", "cy", "original-recording");
  h.session("cy", "2026-09-28T09:00:00Z", "2026-09-28T17:00:00Z", "ben");
  const { by } = await h.overview("2026-09");
  assert.equal(by.ana.lastRecorded, "2026-09-21");
  assert.equal(by.ben.lastRecorded, "2026-09-25");
  assert.equal(by.cy.lastRecorded, null);
  assert.equal(by.cy.stats.workedMinutes, 480, "the hours still count");
});

test("the overview reads sessions through each member's dates", async (t) => {
  const h = fixture(t);
  const queries = recordQueries(t, h.env.DB);
  await h.overview("2026-09");
  const period = queries.find((sql) => /JOIN sessions s ON|FROM sessions s JOIN/.test(sql) && sql.includes("s.start_utc < ?"));
  assert.match(queryPlan(h.sqlite, period), /SEARCH s USING INDEX idx_sessions_user_end \(user_id=\? AND end_utc>\?\)/);
  const newest = queryPlan(h.sqlite, queries.find((sql) => sql.includes("ORDER BY x.end_utc DESC LIMIT 1")));
  assert.match(newest, /SEARCH x USING INDEX idx_sessions_user_end \(user_id=\?\)/);
  assert.doesNotMatch(newest, /TEMP B-TREE/);
});

test("hand-added time is ignored inside earlier team windows too", async (t) => {
  const h = fixture(t);
  enroll(h.sqlite, "ana", [["2026-09-01T00:00:00Z", "team", 1], ["2026-09-20T00:00:00Z", "other", 0]]);
  h.session("ana", "2026-09-10T09:00:00Z", "2026-09-10T17:00:00Z");
  h.session("ana", "2026-09-15T09:00:00Z", "2026-09-15T17:00:00Z", "ana");
  h.session("ana", "2026-09-25T09:00:00Z", "2026-09-25T17:00:00Z");
  assert.equal((await h.overview("2026-09")).by.ana.lastRecorded, "2026-09-10");
});

test("a manager of the team checks their own long session by saving it", async (t) => {
  const h = fixture(t);
  h.sqlite.exec("UPDATE member SET role='admin' WHERE id='m-ben'");
  for (const id of ["ana", "ben"]) {
    enroll(h.sqlite, id, [["2026-01-01T00:00:00Z", "team", 1]]);
    h.session(id, "2026-09-01T06:00:00Z", "2026-09-01T21:00:00Z", id, "original-" + id);
  }
  const { by } = await h.overview("2026-09");
  assert.equal(by.ben.days[0].longSessionMinutes, undefined);
  assert.equal(by.ana.days[0].longSessionMinutes, 900);
});
