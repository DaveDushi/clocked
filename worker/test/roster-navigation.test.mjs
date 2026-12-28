import assert from "node:assert/strict";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { dashboardResponse } from "../.tmp-test/dashboard.js";
import { createWorkspaceModel } from "../.tmp-test/workspace-model.js";

const page = await dashboardResponse().text();
const source = page.match(/<script>\s*([\s\S]*?)<\/script>/)[1];
const between = (start, end) => source.slice(source.indexOf(start), source.indexOf(end, source.indexOf(start)));
const count = (text, pattern) => (text.match(pattern) || []).length;

function ledger(today = "2026-10-22") {
  const context = { ws: { period: "2026-09" }, wsDataToday: () => today, wsModel: createWorkspaceModel() };
  runInNewContext(between("const wsEsc =", "const wsArrow =") + between("const wsChevron =", "function wsMonthSelect()") +
    between("function wsPlural(", "function wsStamp(") + between("function wsLedgerHtml(", "function wsOvertimeLabel("), context);
  return context;
}
const day = (date, extra) => ({ date, minutes: 480, start: "09:00", end: "17:00", breakMinutes: 0, ...extra });

test("weekly expansion starts bounded for managers and preserves user choices", () => {
  const context = ledger();
  const days = ["2026-09-01", "2026-09-08", "2026-09-15"].map((date) => day(date));
  let html = context.wsLedgerHtml(days, "worker", null);
  assert.equal(count(html, /<details class='ws-week'/g), 3);
  assert.equal(count(html, / open>/g), 1, "a manager starts with the newest week only");
  assert.match(html, /data-week='2026-09:worker:2026-09-14' open>/);
  html = context.wsLedgerHtml(days, "", []);
  assert.equal(count(html, / open>/g), 3, "a personal timesheet starts with every week open");
  assert.ok(html.indexOf("2026-09::2026-09-14") < html.indexOf("2026-09::2026-08-31"), "newest week first");
  context.ws.weekStates.set("2026-09:worker:2026-09-07", true);
  context.ws.weekStates.set("2026-09:worker:2026-09-14", false);
  html = context.wsLedgerHtml(days, "worker", null);
  assert.equal(count(html, / open>/g), 1);
  assert.match(html, /data-week='2026-09:worker:2026-09-07' open>/);
  assert.equal(count(context.wsLedgerHtml(days, "", []), / open>/g), 3, "one person's choice does not change another ledger");
  context.ws.weekStates.set("2026-09::2026-09-14", false);
  assert.equal(count(context.wsLedgerHtml(days, "", []), / open>/g), 2);
  context.ws.period = "2026-10";
  html = context.wsLedgerHtml(days, "worker", null);
  assert.match(html, /data-week='2026-10:worker:2026-09-14' open>/, "another month does not inherit state");
  assert.equal(count(html, / open>/g), 1);
});

test("the ledger names this week, marks days without time and flags long sessions", () => {
  const context = ledger("2026-09-17");
  const days = [day("2026-09-08", { longSessionMinutes: 900 }), day("2026-09-15")];
  const html = context.wsLedgerHtml(days, "", [], [], ["2026-09-08", "2026-09-16", "2026-09-17"]);
  assert.equal(count(html, /This week/g), 1);
  assert.ok(html.indexOf("This week") < html.indexOf("2026-09::2026-09-07"));
  assert.match(html, /Check: 15h 00m session/);
  assert.equal(count(html, /Check:/g), 2, "in the row and its accessible name, for the flagged day only");
  assert.equal(count(html, /Listed as Vacation in the timesheet/g), 1, "a recorded day is never vacation");
  assert.match(html, /data-date='2026-09-17'[^>]*>.*?Nothing recorded yet today/);
  assert.match(context.wsLedgerHtml([], "", []), /No time recorded in this period/);
});

function roster(members, period = "2026-10") {
  const elements = new Map();
  const $ = (id) => { if (!elements.has(id)) elements.set(id, { innerHTML: "" }); return elements.get(id); };
  const ws = { mode: "team", page: "timesheets", period, attention: false, expanded: new Set(), query: "", overview: { members, overtimeMode: "disabled", today: "2026-10-22" } };
  const context = { $, ws, wsToday: () => ({ y: 2026, m: 10, d: 22 }), location: { origin: "https://clocked.test" }, wsArrow: "", wsRenderBottom() {}, wsModel: createWorkspaceModel() };
  runInNewContext(between("const wsEsc =", "const wsArrow =") + between("function wsCurrentPeriod()", "function wsCanEdit()") +
    between("function wsMembers()", "function wsTrackingLabel(") + between("function wsRoleTag(", "function wsPeriodNotice()") +
    between("function wsFigure(", "function wsStamp(") + between("function wsOvertimeOn()", "/** Setup steps") +
    between("function wsVisibleMembers()", "function wsRenderBottom()") + between("function wsOvertimeLabel(", "function wsMemberDetail("), context);
  return { $, ws, context };
}
const person = (id, extra = {}) => ({ id, name: id, email: id + "@example.test", role: "member", tracking: "tracking", lastRecorded: null, days: [], stats: { recordedDays: 0, workedMinutes: 0 }, ...extra });

test("roster paging stays bounded, clamps and keeps people without time apart", () => {
  const members = Array.from({ length: 52 }, (_, i) => person("person-" + i, { name: "Person " + i, tracking: i < 40 ? "tracking" : "disabled" }));
  const { $, ws, context } = roster(members);
  const rows = () => count($("wsRosterBody").innerHTML, /<article/g);
  context.wsRenderRoster();
  assert.equal(rows(), 25);
  assert.match($("wsRosterPagerTop").innerHTML, /Showing 1-25 of 40/);
  assert.equal($("wsRosterPagerTop").innerHTML, $("wsRosterPager").innerHTML);
  assert.match($("wsUntracked").innerHTML, /Not recording <span>12<\/span>/);
  assert.equal(count($("wsUntracked").innerHTML, /Showing 1-10 of 12/g), 2);
  assert.equal(count($("wsUntracked").innerHTML, /class='ws-untracked-person'/g), 10);
  ws.rosterPage = 9; ws.untrackedPage = 1;
  context.wsRenderRoster();
  assert.equal(ws.rosterPage, 1, "a page past the end goes back to the last one");
  assert.equal(rows(), 15);
  assert.match($("wsRosterPager").innerHTML, /Showing 26-40 of 40/);
  assert.match($("wsUntracked").innerHTML, /Showing 11-12 of 12/);
  ws.query = "Person 49";
  context.wsRenderRoster();
  assert.match($("wsRosterBody").innerHTML, /Nobody with time this month matches\. See the list below/);
  assert.doesNotMatch($("wsRosterBody").innerHTML, /No members yet/);
  assert.match($("wsUntracked").innerHTML, /Person 49/);
  assert.equal($("wsRosterPager").innerHTML, "");
  ws.query = "nobody";
  context.wsRenderRoster();
  assert.match($("wsRosterBody").innerHTML, /Nobody matches your search/);
  assert.equal($("wsUntracked").hidden, true);
});

test("a past month lists people by the time they have, without today's tracking status", () => {
  const time = { stats: { recordedDays: 1, workedMinutes: 60 } };
  const members = [person("worked", { tracking: "no_device", ...time }), person("also-worked", time), person("idle"), person("off", { tracking: "disabled" })];
  const { $, context } = roster(members, "2026-09");
  context.wsRenderRoster();
  assert.equal(count($("wsRosterBody").innerHTML, /<article/g), 2);
  assert.match($("wsRosterFoot").innerHTML, /2h 00m/);
  assert.match($("wsUntracked").innerHTML, /No time this month <span>2<\/span>/);
  assert.equal(count($("wsUntracked").innerHTML, /<small>No time recorded<\/small>/g), 2);
  const shown = $("wsRosterBody").innerHTML + $("wsUntracked").innerHTML;
  assert.doesNotMatch(shown, /No device connected|Tracking off|nothing recorded yet|Not recording/);
});

test("Show them narrows the roster to the people counted as needing a look", () => {
  const time = { stats: { recordedDays: 1, workedMinutes: 60 } };
  const members = [
    person("fine", { lastRecorded: "2026-10-22", ...time }), person("off", { tracking: "disabled" }),
    person("stopped", { lastRecorded: "2026-10-15", ...time }), person("stuck", { lastRecorded: "2026-10-22", ...time, days: [day("2026-10-21", { longSessionMinutes: 900 })] }),
    person("missing", { tracking: "no_device" }),
  ];
  const { $, ws, context } = roster(members);
  let figures = context.wsTeamFigures(true);
  assert.match(figures, /<span>Need a look<\/span><strong class='mono'>3<\/strong>/);
  assert.match(figures, /aria-pressed='false'>Show them</);
  ws.attention = true;
  figures = context.wsTeamFigures(true);
  assert.match(figures, /aria-pressed='true'>Show everyone</);
  assert.match(figures, /<strong class='mono'>3<\/strong>/, "the figures still cover the whole team");
  assert.deepEqual(Array.from(context.wsVisibleMembers(), (m) => m.id), ["stopped", "stuck", "missing"]);
  context.wsRenderRoster();
  assert.equal(count($("wsRosterBody").innerHTML, /<article/g), 2);
  assert.match($("wsRosterFoot").innerHTML, /People shown.*2h 00m/);
  assert.match($("wsUntracked").innerHTML, /missing/);
  ws.query = "stuck";
  assert.deepEqual(Array.from(context.wsVisibleMembers(), (m) => m.id), ["stuck"]);
  ws.query = "";
  ws.overview.members = [members[0]];
  assert.match(context.wsTeamFigures(true), /Everyone is recording/);
  assert.equal(ws.attention, false, "the filter cannot stay on once nobody needs a look");
});
