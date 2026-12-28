import assert from "node:assert/strict";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { dashboardResponse } from "../.tmp-test/dashboard.js";
import { createWorkspaceModel } from "../.tmp-test/workspace-model.js";

const html = await dashboardResponse().text();
const script = html.match(/<script>\s*([\s\S]*?)<\/script>/)[1];
const between = (start, end) => {
  const from = script.indexOf(start), to = script.indexOf(end, from);
  assert.ok(from >= 0 && to > from, "missing slice: " + start);
  return script.slice(from, to);
};

function harness(search = "", { mode = "team", work = null, today = { y: 2026, m: 10, d: 22 } } = {}) {
  const history = [];
  const context = {
    URL, URLSearchParams, orgId: mode === "personal" ? "" : "harbor", loads: 0,
    wsModel: createWorkspaceModel(),
    ws: { mode, me: { work }, page: "timesheets", period: "", scope: "all", sort: "worked", range: null, workFilter: null, expanded: new Set(["ana"]) },
    wsToday: () => today,
    wsLoadPage() { context.loads++; },
    document: { body: {}, activeElement: null, querySelector: () => ({ focus() { context.focused = true; } }) },
    location: {},
    history: {
      pushState(_, __, path) { history.push(["push", path]); go(path); },
      replaceState(_, __, path) { history.push(["replace", path]); go(path); },
    },
  };
  const go = (path) => {
    const url = new URL(path, "https://clocked.test");
    Object.assign(context.location, { href: url.href, pathname: url.pathname, search: url.search });
  };
  go("/" + search);
  runInNewContext(
    between("function wsCurrentPeriod()", "function wsCanEdit()") +
    between("function wsSyncUrl(push)", "// ---- rendering ----") +
    between("function wsShowMonth(period)", "function wsFigure(") +
    between("const wsLocalDate =", "function wsSetRange(") +
    between("function wsReadUrl()", "async function startWorkspace("), context);
  return { context, ws: context.ws, history, params: () => Object.fromEntries(new URL(context.location.href).searchParams) };
}
const plain = (value) => JSON.parse(JSON.stringify(value));

test("the workspace opens on the current month unless the address names a real past month", () => {
  const open = (search, options) => { const h = harness(search, options); h.context.wsReadUrl(); return h.ws.period; };
  assert.equal(open(""), "2026-10");
  assert.equal(open("", { today: { y: 2027, m: 1, d: 1 } }), "2027-01");
  assert.equal(open("?month=2026-09"), "2026-09");
  assert.equal(open("?month=2025-12"), "2025-12");
  for (const month of ["2026-11", "2027-01", "2026-13", "2026-00", "2026-9", "september", "2026-09-01", ""]) {
    assert.equal(open("?month=" + month), "2026-10", month);
  }
});

test("the address names the month only while a past month is open", () => {
  const h = harness();
  h.context.wsReadUrl();
  h.context.wsSyncUrl();
  assert.deepEqual(h.params(), { team: "harbor" });
  h.ws.expanded = new Set(["ana"]);
  assert.deepEqual(h.history.map(([kind]) => kind), ["replace"]);
  h.context.wsShowMonth("2026-09");
  assert.deepEqual(h.params(), { team: "harbor", month: "2026-09", person: "ana" });
  assert.equal(h.history.at(-1)[0], "push", "Back returns to the previous month");
  assert.equal(h.context.loads, 1);
  assert.deepEqual(Array.from(h.ws.expanded), ["ana"], "the open person stays open in the next month");
  assert.equal(h.context.focused, undefined);
  h.context.document.activeElement = h.context.document.body;
  h.context.wsShowMonth("2026-10");
  assert.equal(h.context.focused, true, "focus lost with the old page goes to the month");
  assert.deepEqual(h.params(), { team: "harbor", person: "ana" });
  const entries = h.history.length;
  h.context.wsShowMonth("2026-11");
  h.context.wsShowMonth("2026-10");
  assert.equal(h.ws.period, "2026-10");
  assert.equal(h.history.length, entries, "future months and the open month do nothing");
});

test("the Stats view survives a reload and unknown values fall back", () => {
  const h = harness("?view=stats&range=2026-08-01_2026-08-15&sort=breaks&person=ana");
  h.context.wsReadUrl();
  assert.equal(h.ws.page, "stats");
  assert.deepEqual(plain(h.ws.range), { preset: "custom", start: "2026-08-01", end: "2026-08-15" });
  h.context.wsSyncUrl();
  assert.deepEqual(h.params(), { view: "stats", range: "2026-08-01_2026-08-15", sort: "breaks", person: "ana", team: "harbor" });
  const range = (value) => plain(h.context.wsReadRange(value));
  assert.deepEqual(range("90"), { preset: "90" });
  assert.deepEqual(range("2025"), { preset: "2025" });
  for (const bad of [null, "", "2027", "2026-08-15_2026-08-01", "2026-12-01_2026-12-02", "x_y", "2025-02-29_2025-03-01", "2026-02-01_2026-02-31", "2026-00-01_2026-01-01", "1999-12-31_2026-01-01"]) assert.deepEqual(range(bad), { preset: "30" }, String(bad));
  const old = harness("?view=nope&sort=nope&year=2025");
  old.context.wsReadUrl();
  assert.deepEqual([old.ws.page, old.ws.sort, old.ws.scope, old.ws.range.preset], ["timesheets", "worked", "all", "2025"]);
  old.context.wsSyncUrl();
  assert.deepEqual(old.params(), { team: "harbor" });
});

test("a custom range with an impossible month is refused instead of breaking the Stats page", () => {
  const h = harness("?view=stats&range=2025-13-01_2025-13-02");
  h.context.wsReadUrl();
  assert.deepEqual(plain(h.ws.range), { preset: "30" });
});

test("the hours filter accepts only the person's own teams", () => {
  const work = { teams: [{ id: "orchard" }] };
  const read = (search, options) => { const h = harness(search, options); h.context.wsReadUrl(); return h.ws.workFilter; };
  assert.equal(read("?hours=orchard", { mode: "worker", work }), "orchard");
  assert.equal(read("?hours=personal", { mode: "worker", work }), "");
  assert.equal(read("?hours=someone-else", { mode: "worker", work }), null);
  assert.equal(read("?hours=orchard", { mode: "team", work }), null);
});

test("This month and Last month cover whole months, across the year in January", () => {
  const dates = (preset, today) => {
    const h = harness("?view=stats&range=" + preset, today && { today });
    h.context.wsReadUrl();
    h.context.wsSyncUrl();
    assert.equal(h.params().range, preset);
    return plain(h.context.wsRangeDates());
  };
  assert.deepEqual(dates("month"), { start: "2026-10-01", end: "2026-10-22" });
  assert.deepEqual(dates("last-month"), { start: "2026-09-01", end: "2026-09-30" });
  const january = { y: 2027, m: 1, d: 1 };
  assert.deepEqual(dates("month", january), { start: "2027-01-01", end: "2027-01-01" });
  assert.deepEqual(dates("last-month", january), { start: "2026-12-01", end: "2026-12-31" });
  assert.deepEqual(dates("last-month", { y: 2028, m: 3, d: 31 }), { start: "2028-02-01", end: "2028-02-29" });
});

test("a real leap day is a valid custom range", () => {
  assert.deepEqual(plain(harness().context.wsReadRange("2024-02-29_2024-02-29")), { preset: "custom", start: "2024-02-29", end: "2024-02-29" });
});

test("the open person is kept in the team address, apart from the Stats person", () => {
  const h = harness("?team=harbor&person=ana");
  h.context.wsReadUrl();
  assert.deepEqual(Array.from(h.ws.expanded), ["ana"]);
  assert.equal(h.ws.scope, "all", "opening a person does not filter Stats");
  h.context.wsSyncUrl();
  assert.deepEqual(h.params(), { team: "harbor", person: "ana" });
  h.ws.expanded.clear();
  h.context.wsSyncUrl(true);
  assert.deepEqual(h.params(), { team: "harbor" });
  const stats = harness("?view=stats&person=ana");
  stats.context.wsReadUrl();
  assert.deepEqual([stats.ws.scope, stats.ws.expanded.size], ["ana", 0]);
  const worker = harness("?person=ana", { mode: "worker" });
  worker.context.wsReadUrl();
  assert.equal(worker.ws.expanded.size, 0);
  worker.context.wsSyncUrl();
  assert.equal("person" in worker.params(), false);
});
