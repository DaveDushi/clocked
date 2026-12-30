import assert from "node:assert/strict";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { dashboardResponse } from "../.tmp-test/dashboard.js";
import { createTimesheetView } from "../.tmp-test/timesheet-view.js";
import { createWorkspaceModel } from "../.tmp-test/workspace-model.js";

const html = await dashboardResponse().text();
const script = html.match(/<script>\s*([\s\S]*?)<\/script>/)[1];
const between = (start, end) => {
  const from = script.indexOf(start), to = script.indexOf(end, from);
  assert.ok(from >= 0 && to > from, "missing slice: " + start);
  return script.slice(from, to);
};
test("redrawing the page keeps the caret in the roster search box", () => {
  const input = (value) => ({ dataset: { role: "search" }, value, selectionStart: 0, selectionEnd: 0, focused: false,
    focus() { this.focused = true; document.activeElement = this; },
    setSelectionRange(start, end) { this.selectionStart = start; this.selectionEnd = end; } });
  const before = Object.assign(input("an"), { selectionStart: 2, selectionEnd: 2 });
  let current = before;
  const document = { title: "", activeElement: before, querySelectorAll: () => [] };
  const main = { contains: (el) => el === current, querySelector: () => null, querySelectorAll: () => [current], focus() {},
    set innerHTML(_) { current = input("an"); }, get innerHTML() { return ""; } };
  runInNewContext(between("function wsRender()", "// Team timesheets") + "\nwsRender();", { document, Array,
    window: { scrollY: 0, scrollTo() {} }, $: () => main, ws: { page: "timesheets", overview: null },
    wsIsTeam: () => true, wsTeamHtml: () => "", wsStatsHtml: () => "", wsPersonalHtml: () => "", wsRenderRoster() {} });
  assert.notEqual(current, before);
  assert.equal(current.focused, true);
  assert.deepEqual([current.selectionStart, current.selectionEnd], [2, 2]);
});

const minute = 60_000;
const settle = async () => { for (let i = 0; i < 5; i++) await new Promise((done) => setImmediate(done)); };

/** A signed-in workspace on 2026-10-22 whose server keeps minutes by date. `h.hold` makes requests wait. */
function harness({ mode = "team", page = "timesheets", range = "2026" } = {}) {
  const elements = new Map(), listeners = {}, requests = [], worked = new Map([["2026-03-10", 60], ["2026-10-05", 60]]);
  const $ = (id) => {
    if (!elements.has(id)) elements.set(id, { value: "", textContent: "", innerHTML: "", classList: { contains: () => false }, on: {},
      addEventListener(name, run) { this.on[name] = run; } });
    return elements.get(id);
  };
  const h = { $, requests, worked, listeners, clock: Date.parse("2026-10-22T12:00:00Z"), hold: null, shown: [] };
  class Clock extends Date { constructor(...args) { super(...(args.length ? args : [h.clock])); } static now() { return h.clock; } }
  const reply = (url, init) => {
    if (init?.method) return { ok: true };
    const period = url.searchParams.get("period");
    const days = [...worked].filter(([date]) => date.startsWith(period)).map(([date, minutes]) => ({ date, minutes, breaks: [], breakCount: 0 }));
    return url.pathname === "/api/hours" ? { period, days, recordedDays: days, sessions: [], today: "2026-10-22" }
      : { period, today: "2026-10-22", overtimeMode: "weekly", members: [{ id: "ana", name: "Ana", days, enteredSessions: 0 }] };
  };
  const context = {
    $, URLSearchParams, Date: Clock, createTimesheetView, wsModel: createWorkspaceModel(), orgId: mode === "team" ? "harbor" : "", memberCount: 0,
    ws: { version: 1, mode, page, period: "2026-10", me: { user: { id: "boss", email: "boss@x.test" } }, workFilter: null, scope: "all",
      range: range.includes("_") ? { preset: "custom", start: range.split("_")[0], end: range.split("_")[1] } : { preset: range },
      months: new Map(), monthOwner: "", loadedAt: 0, annual: null, annualError: "", annualVersion: 0, annualLoading: false, annualKey: "",
      overview: null, overviewVersion: 0, personal: null, day: null, edit: null },
    wsDialogs: [], location: { search: "" }, console,
    document: { hidden: false, addEventListener(name, run) { listeners[name] = run; }, querySelector: () => null, querySelectorAll: () => [] },
    setInterval(run) { h.tick = run; },
    MutationObserver: class { observe() {} }, wsInvalidateSettings() {}, wsLoadDelivery() {}, wsLoadPolicy() {},
    wsToday: () => ({ y: 2026, m: 10, d: 22 }), wsFeedback: () => true, wsSyncBusy() {}, wsRefreshDay() {}, wsRefreshSheet() {}, wsToast() {},
    wsShowMonth() {}, wsSyncUrl() {}, wsOpenDialog() {}, wsDialogHead: () => "", wsEsc: String, wsCanEdit: () => true, wsCanAdd: () => true, wsEditOverlap: () => null,
    wsMember: () => ({ id: "ana", name: "Ana" }), wsDayData: () => h.day, wsActiveView: () => mode === "team" ? h.memberView : context.view(),
    wsDataToday: () => "2026-10-22", wsRouteMessage() {}, wsCloseDialog() {},
    // What the page shows: nothing while loading, otherwise the Stats total.
    wsRender() { const { ws } = context; h.shown.push(ws.page !== "stats" ? "timesheet" : ws.annual ? h.total() : ws.annualError || "loading"); },
    async api(path, init) {
      const url = new URL(path, "https://clocked.test");
      requests.push(init?.method ? init.method : url.searchParams.get("period"));
      const body = reply(url, init); // As it was when the server read it.
      if (h.hold && !init?.method) await h.hold;
      if (h.offline) throw new Error("offline");
      return { ok: true, json: async () => body };
    },
  };
  h.memberView = { async edit() { h.change?.(); return true; } };
  runInNewContext(
    between("function wsCurrentPeriod()", "function wsCanEdit()") +
    between("const personalView = createTimesheetView({", "const memberView = createTimesheetView({") +
    between("function workQuery(prefix)", "function workOptions(") +
    between("function wsLoadPage()", "async function wsLoadPending()") +
    between("const wsLocalDate =", "function wsReadRange(") +
    between("function wsSetRange(range)", "function wsSetWindow(") +
    between("function wsOpenEdit(sessionId", "function wsActiveView()") +
    between("async function wsSubmitEdit(event)", "let wsToastTimer") +
    between('for (const id of ["dlgSettings", "dlgMember"])', "function wsOpenSettings(") +
    between('document.addEventListener("visibilitychange"', "let projectState,") +
    "\nfunction view() { return personalView; }", context);
  h.context = context; h.ws = context.ws;
  h.total = () => (context.ws.annual.members ?? [context.ws.annual]).flatMap((m) => m.days).reduce((sum, day) => sum + day.minutes, 0);
  h.take = () => requests.splice(0);
  h.open = async (name) => { context.ws.page = name; context.wsRender(); await context.wsLoadPage(); };
  h.edit = async (fields, segment, change) => {
    h.change = change;
    h.day = { sessions: segment ? [segment] : [] };
    context.ws.day = { userId: mode === "team" ? "ana" : "", date: "" };
    context.wsOpenEdit(segment?.id ?? "");
    if (!fields) { const button = {}; await context.wsRemoveSession(button); await context.wsRemoveSession(button); }
    else {
      for (const [id, value] of Object.entries({ editStart: "09:00", editEnd: "10:00", ...fields })) $(id).value = value;
      $("editOvernight").checked = !!fields.overnight;
      await context.wsSubmitEdit({ preventDefault() {} });
    }
    await settle();
  };
  return h;
}
const segment = (start, end) => ({ id: "s1", timezone: "UTC", sessionStartUtc: start, sessionEndUtc: end, start: "", end: "" });
const year = ["2026-01", "2026-02", "2026-03", "2026-04", "2026-05", "2026-06", "2026-07", "2026-08", "2026-09", "2026-10"];
const sorted = (list) => [...new Set(list)].sort();

for (const mode of ["team", "worker"]) {
  test(`${mode}: Stats reuses the month already on the timesheet and loads the rest once`, async () => {
    const h = harness({ mode });
    await h.open("timesheets");
    assert.deepEqual(h.take(), ["2026-10"]);
    await h.open("stats");
    assert.deepEqual(h.take(), year.slice(0, 9));
    assert.equal(h.shown.at(-1), 120);
    await h.open("timesheets");
    h.take();
    await h.open("stats");
    h.context.wsSetRange({ preset: "month" });
    await settle();
    assert.equal(h.shown.at(-1), 60);
    assert.deepEqual(h.take(), []);
  });

  test(`${mode}: Stats shows what the timesheet reloaded after a tab return`, async () => {
    const h = harness({ mode, page: "stats", range: "month" });
    await h.open("stats");
    assert.equal(h.shown.at(-1), 60);
    await h.open("timesheets");
    h.take();
    h.clock += 10 * minute;
    h.worked.set("2026-10-05", 90);
    h.listeners.visibilitychange();
    await settle();
    assert.deepEqual(h.take(), ["2026-10"]);
    h.clock += minute;
    await h.open("stats");
    assert.deepEqual(h.take(), []);
    assert.deepEqual([h.shown.at(-1), h.total()], [90, 90]);
  });

  test(`${mode}: Stats shows what the timesheet reloaded when switching pages`, async () => {
    const h = harness({ mode, page: "stats", range: "month" });
    await h.open("stats");
    h.clock += 6 * minute;
    h.worked.set("2026-10-05", 90);
    await h.open("timesheets");
    h.take();
    h.clock += 4 * minute;
    await h.open("stats");
    assert.deepEqual(h.take(), []);
    assert.deepEqual([h.shown.at(-1), h.total()], [90, 90]);
  });
}

for (const mode of ["team", "worker"]) {
  test(`${mode}: a month seen in the last hour shows at once and is still asked for again`, async () => {
    const h = harness({ mode });
    const data = () => mode === "team" ? h.ws.overview : h.ws.personal;
    const minutes = () => (data().members ? data().members[0].days : data().days).reduce((sum, day) => sum + day.minutes, 0);
    const show = (period) => { h.ws.period = period; if (mode === "team") h.ws.overview = null; return h.context.wsLoadPage(); };
    await h.open("timesheets");
    h.worked.set("2026-09-10", 30);
    await show("2026-09");
    assert.deepEqual(h.take(), ["2026-10", "2026-09"]);
    h.clock += 10 * minute;
    h.worked.set("2026-10-05", 90);
    let release;
    h.hold = new Promise((done) => { release = done; });
    const back = show("2026-10");
    assert.deepEqual([data().period, minutes()], ["2026-10", 60], "the kept month is on screen before the answer");
    assert.deepEqual(h.take(), ["2026-10"], "and the request has still been sent");
    h.hold = null; release(); await back; await settle();
    assert.equal(minutes(), 90);
    h.clock += 61 * minute;
    h.hold = new Promise((done) => { release = done; });
    const old = show("2026-09");
    assert.ok(!data() || data().period !== "2026-09", "a month kept for over an hour is not shown");
    h.hold = null; release(); await old; await settle();
    assert.deepEqual([data().period, minutes()], ["2026-09", 30]);
  });
}

test("an edit reloads only its month and the months beside it", async () => {
  const cases = [
    ["added", { editDate: "2026-03-10" }, null, ["2026-02", "2026-03", "2026-04"], { "2026-03-10": 100 }, 160],
    ["changed on the same day", { editDate: "2026-03-10" }, segment("2026-03-10T08:00:00Z", "2026-03-10T09:00:00Z"), ["2026-02", "2026-03", "2026-04"], { "2026-03-10": 45 }, 105],
    ["moved to another month", { editDate: "2026-08-10" }, segment("2026-03-10T08:00:00Z", "2026-03-10T09:00:00Z"),
      ["2026-02", "2026-03", "2026-04", "2026-07", "2026-08", "2026-09"], { "2026-03-10": 0, "2026-08-10": 70 }, 130],
    ["overnight at a month end", { editDate: "2026-05-31", editStart: "22:00", editEnd: "03:00", overnight: true }, null, ["2026-04", "2026-05", "2026-06"], { "2026-05-31": 120, "2026-06-01": 180 }, 420],
    ["removed", null, segment("2026-03-10T08:00:00Z", "2026-03-10T09:00:00Z"), ["2026-02", "2026-03", "2026-04"], { "2026-03-10": 0 }, 60],
    ["removed after running for weeks", null, segment("2026-03-10T08:00:00Z", "2026-05-02T09:00:00Z"), ["2026-02", "2026-03", "2026-04", "2026-05", "2026-06"], { "2026-03-10": 0 }, 60],
  ];
  for (const [name, fields, session, expected, change, total] of cases) {
    const h = harness({ page: "stats" });
    await h.open("stats");
    assert.deepEqual(h.take(), year);
    h.shown.length = 0;
    await h.edit(fields, session, () => { for (const entry of Object.entries(change)) h.worked.set(...entry); });
    // The team timesheet also reloads the month it is on.
    assert.deepEqual(sorted(h.take()), sorted([...expected, "2026-10"]), name);
    assert.deepEqual(sorted(h.shown), [total, "loading"], name + " never shows the old total");
  }
});

test("a worker's edit reloads through the timesheet and leaves the other months", async () => {
  const h = harness({ mode: "worker", page: "stats" });
  await h.open("stats");
  await h.context.view().load({ key: "boss:2026-03", period: "2026-03", hoursUrl: "/api/hours?period=2026-03", editUrl: "/api/manual-session" });
  h.take();
  h.worked.set("2026-03-10", 30);
  await h.edit({ editDate: "2026-03-10" }, segment("2026-03-10T08:00:00Z", "2026-03-10T09:00:00Z"));
  assert.deepEqual(h.take(), ["PATCH", "2026-03", "2026-02", "2026-03", "2026-04"]);
  assert.equal(h.shown.at(-1), 90);
});

test("an edit made on the timesheet is in Stats on the next visit", async () => {
  const h = harness();
  await h.open("stats");
  await h.open("timesheets");
  await h.edit({ editDate: "2026-10-05" }, segment("2026-10-05T08:00:00Z", "2026-10-05T09:00:00Z"), () => h.worked.set("2026-10-05", 10));
  h.take(); h.shown.length = 0;
  await h.open("stats");
  assert.deepEqual(h.take(), ["2026-09"], "October came with the timesheet's own reload");
  assert.equal(h.shown.at(-1), 70);
});

test("an answer from before an edit is never reused", async () => {
  const h = harness({ range: "month" });
  let release;
  h.hold = new Promise((done) => { release = done; });
  const loading = h.open("stats"), timesheet = h.context.wsLoadOverview(true);
  h.hold = null;
  await h.edit({ editDate: "2026-10-05" }, segment("2026-10-05T08:00:00Z", "2026-10-05T09:00:00Z"), () => h.worked.set("2026-10-05", 10));
  assert.equal(h.shown.at(-1), 10);
  release();
  await loading; await timesheet; await settle();
  h.take();
  h.context.wsSetRange({ preset: "custom", start: "2026-10-01", end: "2026-10-20" });
  await settle();
  assert.deepEqual(h.take(), [], "the month loaded after the edit is still there");
  assert.deepEqual([h.shown.at(-1), h.total()], [10, 10]);
});

test("loaded months never cross to another team, filter or account", async () => {
  for (const [name, change] of [
    ["team", (h) => { h.context.orgId = "orchard"; }],
    ["account", (h) => { h.ws.me = { user: { id: "ben", email: "ben@x.test" } }; }],
    ["filter", (h) => { h.ws.workFilter = "harbor"; }],
  ]) {
    const h = harness({ mode: name === "filter" ? "worker" : "team", range: "month" });
    await h.open("timesheets"); await h.open("stats");
    let release;
    h.hold = new Promise((done) => { release = done; });
    const late = h.open("timesheets");
    h.hold = null;
    change(h);
    h.worked.set("2026-10-05", 5);
    h.take();
    await h.open("stats");
    assert.deepEqual(h.take(), ["2026-10"], name);
    assert.equal(h.shown.at(-1), 5, name);
    release(); await late; await settle();
    h.take();
    h.context.wsSetRange({ preset: "custom", start: "2026-10-01", end: "2026-10-20" });
    await settle();
    assert.deepEqual(h.take(), [], name + " asks for nothing more");
    assert.equal(h.total(), 5, name + " after a late answer");
  }
  const start = between("async function startWorkspace(", "$(\"wsName\").textContent");
  assert.match(start, /ws\.months = new Map\(\)/, "signing in again starts empty");
  assert.match(start, /\+\+ws\.annualVersion; ws\.annual = null;[^\n]*ws\.annualKey = ""/);
});

test("coming back to a tab reloads recent months, and all of them after an hour", async () => {
  const h = harness({ page: "stats" });
  await h.open("stats");
  h.take();
  const back = async (minutes) => { h.clock += minutes * minute; h.shown.length = 0; h.listeners.visibilitychange(); await settle(); return h.take(); };
  assert.deepEqual(await back(4), [], "a short absence");
  h.worked.set("2026-10-05", 90);
  assert.deepEqual(await back(1), ["2026-09", "2026-10"]);
  assert.deepEqual(h.shown, ["loading", 150], "the old total is not shown meanwhile");
  assert.deepEqual(await back(60), year);
  h.context.document.hidden = true;
  assert.deepEqual(await back(60), [], "leaving the tab");
});

for (const mode of ["team", "worker"]) {
  test(`${mode}: a timesheet left on screen reloads every five minutes, and only while nobody is working in it`, async () => {
    const h = harness({ mode });
    await h.open("timesheets");
    h.take();
    const tick = async (minutes) => { h.clock += minutes * minute; h.shown.length = 0; h.tick(); await settle(); return h.take(); };
    assert.deepEqual(await tick(4), [], "too soon");
    h.worked.set("2026-10-05", 90);
    assert.deepEqual(await tick(1), ["2026-10"]);
    assert.ok(!h.shown.includes("loading"));
    assert.deepEqual(await tick(1), [], "counted from the last load");
    h.context.document.activeElement = { tagName: "SELECT" };
    for (const name of ["keydown", "input", "pointerdown"]) {
      h.clock += 5 * minute;
      h.listeners[name]();
      assert.deepEqual(await tick(0), [], "someone just used the page");
      assert.deepEqual(await tick(1), ["2026-10"], "a field that merely kept focus");
    }
    h.clock += 4 * minute;
    h.context.wsDialogs.push({ id: "dlgDay" });
    assert.deepEqual(await tick(1), [], "a dialog is open");
    h.context.wsDialogs.length = 0;
    h.context.document.hidden = true;
    assert.deepEqual(await tick(1), [], "the tab is hidden");
    h.context.document.hidden = false;
    h.ws.period = "2026-09"; h.context.location.search = "?month=2026-09";
    assert.deepEqual(await tick(1), [], "a past month does not change by itself");
    h.ws.period = "2026-10"; h.context.location.search = "";
    h.ws.page = "stats";
    assert.deepEqual(await tick(1), [], "Stats is left alone");
    h.ws.page = "timesheets";
    assert.deepEqual(await tick(1), ["2026-10"]);
    h.clock = Date.parse("2026-11-01T12:00:00Z");
    h.context.wsToday = () => ({ y: 2026, m: 11, d: 1 });
    assert.deepEqual(await tick(0), ["2026-11"], "the month turned over while it was open");
  });
}

test("a timesheet that failed to load is tried again by itself", async () => {
  const own = harness({ mode: "worker" });
  own.offline = true;
  await own.open("timesheets");
  own.offline = false;
  own.take();
  own.clock += 5 * minute;
  own.tick();
  await settle();
  assert.deepEqual(own.take(), ["2026-10"]);
  assert.equal(own.ws.personal?.period, "2026-10");

  const team = harness();
  await team.open("timesheets");
  team.take();
  team.ws.busy = true; // As a member's month that failed to load leaves it.
  team.clock += 5 * minute;
  team.tick();
  await settle();
  assert.deepEqual(team.take(), ["2026-10"]);
});

test("Stats does not reuse a timesheet that has been open for a while", async () => {
  const h = harness({ range: "month" });
  await h.open("timesheets");
  h.clock += 5 * minute;
  h.worked.set("2026-10-05", 90);
  h.take();
  await h.open("stats");
  assert.deepEqual(h.take(), ["2026-10"]);
  assert.equal(h.shown.at(-1), 90);
});

test("closing settings starts Stats over, because the rules or the team may have changed", async () => {
  for (const dialog of ["dlgSettings", "dlgMember"]) {
    const h = harness();
    await h.open("stats"); await h.open("timesheets");
    h.take();
    h.$(dialog).on.close();
    await h.open("stats");
    assert.deepEqual(h.take(), year, dialog);
  }
});

test("a failed reload after an edit shows the error and recovers", async () => {
  const h = harness({ page: "stats" });
  await h.open("stats");
  h.offline = true;
  h.shown.length = 0;
  await h.edit({ editDate: "2026-03-10" }, null, () => h.worked.set("2026-03-10", 45));
  assert.ok(!h.shown.includes(120));
  assert.match(h.shown.at(-1), /Could not load these dates/);
  h.offline = false;
  h.take();
  await h.context.wsLoadYear();
  assert.deepEqual(h.take(), ["2026-02", "2026-03", "2026-04"]);
  assert.equal(h.shown.at(-1), 105);
});

test("dragging across the calendar marks days only when the selection changes", () => {
  const handlers = {}, writes = [], picked = [];
  const cells = Array.from({ length: 5 }, (_, i) => ({ dataset: { date: "2026-10-0" + (i + 1) }, marked: false,
    classList: { toggle(name, on) { writes.push(i); cells[i].marked = on; }, remove() { cells[i].marked = false; } }, closest() { return this; } }));
  const on = (name, run) => { handlers[name] = run; };
  let under = null;
  runInNewContext(between("let wsBrush = null;", "// ---- events ----"), {
    $: () => ({ addEventListener: on }), ws: {}, setTimeout() {}, wsSetWindow: (...range) => picked.push(range.sort()),
    document: { addEventListener: on, elementFromPoint: () => under, querySelectorAll: () => cells },
  });
  const move = (cell, x) => { under = cell; writes.length = 0; handlers.pointermove({ clientX: x, clientY: 0 }); return writes.length; };
  const marked = () => cells.filter((cell) => cell.marked).map((cell) => cell.dataset.date.slice(-1)).join("");
  const press = () => handlers.pointerdown({ pointerType: "mouse", button: 0, clientX: 0, clientY: 0, target: cells[1] });

  press();
  assert.equal(move(cells[1], 3), 0, "a click that shakes a little is not a drag");
  assert.equal(move(cells[1], 8), 5);
  assert.equal(marked(), "2");
  assert.equal(move(cells[1], 10), 0, "still on the same day");
  assert.equal(move(cells[3], 40), 5);
  assert.equal(marked(), "234");
  assert.equal(move(null, 90), 0, "outside the calendar the last day stays");
  assert.equal(marked(), "234");
  assert.equal(move(cells[0], 1), 5, "back past the start, close to where the press was");
  assert.equal(marked(), "12");
  cells[0] = { ...cells[0], marked: false };
  assert.equal(move(cells[0], 1), 5, "a redrawn chart is marked again");
  handlers.pointerup();
  assert.deepEqual(picked, [["2026-10-01", "2026-10-02"]]);

  press();
  move(cells[1], 2);
  handlers.pointerup();
  assert.equal(picked.length, 1, "a click selects no range");
});
