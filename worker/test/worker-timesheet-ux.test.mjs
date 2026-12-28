import assert from "node:assert/strict";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { dashboardResponse } from "../.tmp-test/dashboard.js";
import { createWorkspaceModel } from "../.tmp-test/workspace-model.js";

const html = await dashboardResponse().text();
const script = html.match(/<script>\s*([\s\S]*?)<\/script>/)[1];
const between = (start, end) => script.slice(script.indexOf(start), script.indexOf(end, script.indexOf(start)));
const recordedDay = { date: "2026-09-01", start: "09:00", end: "17:30", minutes: 480, breakMinutes: 30 };
function personalView(permission, status, recorded = false, { me = {}, data = {}, delivery = null, mode = "worker", today = { y: 2026, m: 10, d: 22 }, period = "2026-09" } = {}) {
  const now = Date.UTC(today.y, today.m - 1, today.d, 12);
  class FixedDate extends Date { constructor(...args) { super(...(args.length ? args : [now])); } }
  const context = {
    ws: { mode, period, delivery, me: { user: { email: "ana@example.test" }, tzav8Enabled: true, editPermission: permission, tracking: { status }, ...me }, personal: { period, totalMinutes: recorded ? 480 : 0, recordedDays: recorded ? [recordedDay] : [], sessions: [], ...data } },
    Date: FixedDate, wsToday: () => today, wsMonthSelect: () => "<select></select>",
    wsState: () => "loading", wsModel: createWorkspaceModel(),
    wsLedgerHtml: () => "<section id='recorded-days'>Days</section>", BREAK_NOTE: "Break note",
  };
  runInNewContext(between("const wsEsc =", "const wsArrow =") + between("function wsCurrentPeriod()", "function wsMembers()") + between("function wsDataToday()", "function wsPeriodNotice()") +
    between("function wsFigure(", "function wsState(") + between("function wsLongFact(", "function wsOpenSendAll(") + between("function wsPersonalTrackingHtml()", "// Stats"), context);
  return context.wsPersonalHtml();
}

test("worker correction guidance and missing-day actions follow actual permission", () => {
  for (const recorded of [false, true]) {
    const locked = personalView("none", "tracking", recorded);
    assert.match(locked, /Your team manager handles corrections/);
    assert.doesNotMatch(locked, /data-action='add-day'/);
    const addOnly = personalView("add_only", "tracking", recorded);
    assert.match(addOnly, /You can add missing time. Ask your team manager to change existing sessions./);
    assert.match(addOnly, /data-action='add-day' data-user=''/);
    assert.equal(addOnly.includes("id='recorded-days'"), recorded);
    if (recorded) assert.ok(addOnly.indexOf("data-action='add-day'") < addOnly.indexOf("id='recorded-days'"));
    const full = personalView("full", "tracking", recorded);
    assert.match(full, /You can add missing time and edit existing sessions/);
    assert.match(full, /data-action='add-day'/);
    assert.doesNotMatch(full, /Your team manager handles corrections/);
  }
});

test("empty worker months distinguish a missing connection, paused sync and an enabled connection", () => {
  const missing = personalView("none", "no_device");
  assert.match(missing, /No device connected/);
  assert.match(missing, /Creating a device token alone does not connect the app/);
  assert.match(missing, /data-action='settings-desktop'/);
  assert.match(missing, /Connect a device by hand/);
  assert.match(missing, /href='\/download'/);
  const current = { period: "2026-10" };
  const paused = personalView("none", "disabled", false, current);
  assert.match(paused, /Cloud sync is paused/);
  assert.match(paused, /may still record locally/);
  assert.match(paused, /queued records upload when sync resumes/);
  assert.match(personalView("none", "tracking", false, current), /Device connected and cloud sync enabled/);
  for (const status of ["tracking", "disabled"]) {
    const past = personalView("none", status);
    assert.match(past, /No time was recorded in September 2026\./);
    assert.doesNotMatch(past, /Cloud sync|cloud sync/, "today's sync says nothing about an earlier month");
  }
  assert.doesNotMatch(personalView("none", "no_device", true), /Connect a device/);
});

test("workers with locked sessions can mark duty and see work alongside it", async () => {
  assert.match(personalView("none", "tracking"), /data-action='duty'/);
  const context = { ws: { period: "2026-09" }, wsEsc: String, wsDataToday: () => "2026-10-22", wsModel: createWorkspaceModel() };
  runInNewContext(between("const wsChevron =", "function wsMonthSelect()") + between("function wsPlural(", "function wsStamp(") + between("function wsLedgerHtml(", "function wsMemberDetail("), context);
  const days = [{ date: "2026-09-01", start: "09:00", end: "11:00", minutes: 120, breakMinutes: 0 }];
  const ledger = context.wsLedgerHtml(days, "", [], ["2026-09-01", "2026-09-02"]);
  assert.match(ledger, /Tzav 8 days: 2/);
  assert.match(ledger, /ws-duty-tag'>Tzav 8<\/span><span class='ws-day-span mono'>09:00/);
  assert.match(ledger, /data-date='2026-09-02'.*ws-duty-tag'>Tzav 8<.*No time recorded/);
  assert.equal(days.length, 1);
});

test("the timesheet says where the hours go and escapes the recipients", () => {
  const delivery = { recipients: ["<img src=x>@example.test"], sendDay: 5, sendTime: "06:00", sendTimezone: Intl.DateTimeFormat().resolvedOptions().timeZone, sendFrequency: "monthly" };
  const early = { delivery, today: { y: 2026, m: 10, d: 2 } };
  const automatic = personalView("none", "tracking", true, early);
  assert.match(automatic, /September 2026 will be emailed to <b>&lt;img src=x&gt;@example\.test<\/b> on Mon, Oct 5 at 06:00\./);
  assert.doesNotMatch(automatic, /<img/);
  assert.doesNotMatch(automatic, /Change delivery/, "a worker cannot change delivery");
  assert.match(personalView("none", "tracking", true, { delivery: { ...delivery, sendDay: 0 } }), /when a manager sends them/);
  const own = personalView("full", "tracking", true, { mode: "personal", delivery: { ...delivery, sendDay: 0 } });
  assert.match(own, /when you send them. Automatic email is off/);
  assert.match(own, /Change delivery/);
});

test("the current month warns when recording stopped and stays quiet for past months", () => {
  const current = { period: "2026-10", data: { today: "2026-10-22", weekMinutes: 0, recordedDays: [{ ...recordedDay, date: "2026-10-16" }] } };
  assert.match(personalView("none", "tracking", true, current), /Nothing recorded since Fri, Oct 16/);
  const recent = { ...current, data: { ...current.data, recordedDays: [{ ...recordedDay, date: "2026-10-20" }] } };
  assert.doesNotMatch(personalView("none", "tracking", true, recent), /Nothing recorded since/);
  assert.match(personalView("none", "no_device", true, recent), /No computer is connected/);
  assert.doesNotMatch(personalView("none", "no_device", true), /No computer is connected|Nothing recorded since/);
});

test("the manager's address stays one intact mailto link", () => {
  const link = (email) => personalView("none", "tracking", true, { me: { managers: [{ name: "Pat <b>", email }] } }).match(/<a href='([^']*)'>Email Pat &lt;b&gt;<\/a>/);
  const plain = link("pat@example.test");
  assert.ok(plain);
  assert.match(plain[1], /^mailto:pat%40example\.test\?subject=My%20clocked%20timesheet%2C%20September%202026$/);
  assert.ok(link("pat.o'brien@example.test"), "an apostrophe in the address must not end the href attribute");
});

test("delivery text names a foreign zone and never promises a past month a send it will not get", () => {
  const local = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const foreign = local === "Asia/Tokyo" ? "Europe/Berlin" : "Asia/Tokyo";
  const delivery = { recipients: ["payroll@example.test"], sendDay: 5, sendTime: "06:00", sendTimezone: foreign, sendFrequency: "monthly" };
  const view = (day, period, extra = {}) => personalView("none", "tracking", true, { delivery: { ...delivery, ...extra }, today: { y: 2026, m: 10, d: day }, period });
  assert.ok(view(2, "2026-09").includes("on Mon, Oct 5 at 06:00 (" + foreign + ")."));
  assert.match(view(22, "2026-10"), /October 2026 will be emailed .* on Thu, Nov 5/);
  assert.doesNotMatch(view(22, "2026-09"), /will be emailed/);
  assert.doesNotMatch(view(2, "2026-08"), /will be emailed/);
  assert.match(view(2, "2026-10", { sendFrequency: "weekly" }), /The last seven days will be emailed/);
  assert.doesNotMatch(view(2, "2026-09", { sendFrequency: "weekly" }), /will be emailed/);
});
