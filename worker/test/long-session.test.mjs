import assert from "node:assert/strict";
import { test } from "node:test";
import { LONG_SESSION_MINUTES, buildTimesheet, summarizeMonth } from "../.tmp-test/report.js";
import { createWorkspaceModel } from "../.tmp-test/workspace-model.js";
import { testDatabase } from "./helpers/database.mjs";

const model = createWorkspaceModel();
const session = (start, end, editedBy = null) => ({
  id: start, user_id: "worker", start_utc: start, end_utc: end, timezone: "UTC",
  start_reason: "unlock", end_reason: "lock", edited_by: editedBy, replaces_id: null,
});
const summarize = (rows, period = "2026-09") => summarizeMonth(rows, period, "UTC", new Date("2026-12-01T00:00:00Z"));
const flags = (rows, period) => summarize(rows, period).recordedDays.map((day) => [day.date, day.longSessionMinutes]);

test("a session is flagged from exactly 14 hours", () => {
  assert.equal(LONG_SESSION_MINUTES, 840);
  assert.deepEqual(flags([session("2026-09-01T06:00:00Z", "2026-09-01T20:00:00Z")]), [["2026-09-01", 840]]);
  assert.deepEqual(flags([session("2026-09-01T06:00:00Z", "2026-09-01T19:59:00Z")]), [["2026-09-01", undefined]]);
});

test("a long session flags every day it touches with its full length", () => {
  assert.deepEqual(flags([session("2026-09-01T20:00:00Z", "2026-09-03T04:00:00Z"), session("2026-09-04T09:00:00Z", "2026-09-04T17:00:00Z")]),
    [["2026-09-01", 1920], ["2026-09-02", 1920], ["2026-09-03", 1920], ["2026-09-04", undefined]]);
  const acrossMonths = [session("2026-09-30T18:00:00Z", "2026-10-01T09:00:00Z")];
  assert.deepEqual(flags(acrossMonths), [["2026-09-30", 900]]);
  assert.deepEqual(flags(acrossMonths, "2026-10"), [["2026-10-01", 900]]);
});

test("a long day of separate sessions is not a long session, and the longest one is reported", () => {
  assert.deepEqual(flags([session("2026-09-01T00:00:00Z", "2026-09-01T10:00:00Z"), session("2026-09-01T11:00:00Z", "2026-09-01T21:00:00Z")]), [["2026-09-01", undefined]]);
  assert.deepEqual(flags([session("2026-09-01T00:00:00Z", "2026-09-01T15:00:00Z"), session("2026-09-01T06:00:00Z", "2026-09-01T22:00:00Z")]), [["2026-09-01", 960]]);
});

test("a manager's save clears the flag and the worker's own save does not", () => {
  const bounds = ["2026-09-01T06:00:00Z", "2026-09-01T21:00:00Z"];
  assert.deepEqual(flags([session(...bounds, "manager")]), [["2026-09-01", undefined]]);
  assert.deepEqual(flags([session(...bounds, "worker")]), [["2026-09-01", 900]]);
  const editor = (editedBy) => summarize([session(...bounds, editedBy)]).sessions[0];
  assert.equal(model.longSession(editor("manager")), false);
  assert.equal(model.longSession(editor("worker")), true);
  assert.equal(model.longSession(editor(null)), true);
});

test("the day flag and the session it points to agree just under 14 hours", () => {
  for (const [end, long] of [["19:59:00", false], ["19:59:29", false], ["19:59:40", true], ["20:00:00", true]]) {
    const { recordedDays, sessions } = summarize([session("2026-09-01T06:00:00Z", "2026-09-01T" + end + "Z")]);
    assert.equal(!!recordedDays[0].longSessionMinutes, long, end);
    assert.equal(model.longSession(sessions[0]), long, end);
  }
});

test("saving one's own long session only checks it for managers and people without a team", async (t) => {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  sqlite.exec(`INSERT INTO organization (id,name,slug,metadata,createdAt) VALUES ('a','A','a','{"plan":"team"}',1), ('b','B','b','{"plan":"team"}',1);`);
  const add = (id, memberships, editedBy = id) => {
    sqlite.prepare("INSERT INTO user (id,name,email,emailVerified,createdAt,updatedAt) VALUES (?,?,?,1,1,1)").run(id, id, id + "@example.test");
    for (const [org, role] of memberships) sqlite.prepare("INSERT INTO member (id,organizationId,userId,role,createdAt) VALUES (?,?,?,?,1)").run(org + "-" + id, org, id, role);
    sqlite.prepare("INSERT INTO sessions (id,user_id,start_utc,end_utc,timezone,edited_by) VALUES (?,?,'2026-09-01T06:00:00Z','2026-09-01T21:00:00Z','UTC',?)").run("session-" + id, id, editedBy);
  };
  add("worker", [["a", "member"]]);
  add("owner", [["a", "owner"]]);
  add("solo", []);
  add("mixed", [["a", "member"], ["b", "admin"]]);
  add("untouched", [["a", "owner"]], null);
  add("corrected", [["a", "member"]], "owner");
  const checked = async (userId, organizationId) => {
    const sheet = await buildTimesheet({ env: { DB, REPORT_TZ: "UTC" }, userId, organizationId, period: "2026-09", scope: { kind: "personal" }, includeProjects: false });
    assert.equal(sheet.sessions[0].checked, !sheet.recordedDays[0].longSessionMinutes, "the day and its session agree");
    assert.equal(model.longSession(sheet.sessions[0]), !sheet.sessions[0].checked);
    return sheet.sessions[0].checked;
  };
  assert.equal(await checked("worker", "a"), false);
  assert.equal(await checked("worker"), false, "a worker's own view shows the same flag");
  assert.equal(await checked("owner", "a"), true);
  assert.equal(await checked("solo"), true);
  assert.equal(await checked("untouched", "a"), false, "nobody has saved it");
  assert.equal(await checked("corrected", "a"), true);
  assert.equal(await checked("mixed", "a"), false, "managing another team does not approve hours in this one");
  assert.equal(await checked("mixed", "b"), true);
  assert.equal(await checked("mixed"), false);
});
