import assert from "node:assert/strict";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { dashboardResponse } from "../.tmp-test/dashboard.js";
import { createWorkspaceModel } from "../.tmp-test/workspace-model.js";
import { selectPrimaryMembership } from "../.tmp-test/memberships.js";

const html = await dashboardResponse().text();
const script = html.match(/<script>\s*([\s\S]*?)<\/script>/)[1];
const between = (start, end) => script.slice(script.indexOf(start), script.indexOf(end, script.indexOf(start)));
const membership = (organizationId, role, createdAt) => ({
  id: organizationId, organizationId, name: organizationId, role, createdAt, plan: "team", cap: 50, memberCount: 2,
});
const me = {
  user: { id: "manager", email: "manager@example.test" },
  orgs: [membership("harbor", "owner", "2026-01-01"), membership("orchard", "admin", "2026-01-02"), membership("worker-only", "member", "2026-01-03")],
};
const settle = () => new Promise((resolve) => setImmediate(resolve));

function harness() {
  const elements = new Map();
  const $ = (id) => {
    if (!elements.has(id)) elements.set(id, {
      value: "", textContent: "", innerHTML: "", classes: new Set(),
      classList: { toggle(name, on) { if (on) $(id).classes.add(name); else $(id).classes.delete(name); }, remove(name) { $(id).classes.delete(name); } },
      setAttribute() {}, appendChild(child) { child.parentNode = this; },
    });
    return elements.get(id);
  };
  const storage = new Map();
  const requests = [];
  const context = {
    $, URL, URLSearchParams, Date, wsPrimaryMembership: selectPrimaryMembership,
    ws: { version: 0, overviewVersion: 0, annualVersion: 0 }, wsDialogs: [],
    document: { querySelector: () => null },
    location: { href: "https://clocked.test/?month=2026-09", pathname: "/", search: "?month=2026-09" },
    history: { replaceState(_, __, path) { const url = new URL(path, "https://clocked.test"); context.location.href = url.href; context.location.search = url.search; } },
    localStorage: { getItem: (key) => storage.get(key), setItem: (key, value) => storage.set(key, value), removeItem: (key) => storage.delete(key) },
    wsModel: createWorkspaceModel(),
    personalView: { clear() {} }, memberView: { clear() {} },
    async wsRefreshTracking() {},
    wsCloseDialog() {}, wsRender() {}, wsRefreshSheet() {}, wsRenderBottom() {}, wsRenderPending() {},
    wsToday: () => ({ y: 2026, m: 10, d: 22 }), wsCurrentPeriod: () => "2026-10",
    wsShow: (id, visible) => $(id).classList.toggle("hidden", !visible),
    emailLoadVersion: 0, hoursLoadVersion: 0, inactivityLoadVersion: 0, timePolicyVersion: 0, workerPermissionsVersion: 0,
    api: async (path) => {
      requests.push(path);
      const team = new URL(path, "https://clocked.test").searchParams.get("organizationId");
      return { ok: true, json: async () => path.includes("overview") ? { members: [{ id: team + "-worker" }] } : path.includes("list-invitations") ? [] : { policy: null } };
    },
  };
  runInNewContext(
    between("const wsEsc =", "const wsArrow =") +
    between("function isManagerRoleC(role)", "function roleLabel(role)") +
    between("function wsRoleTag(role)", '/** "Today"') +
    between("async function wsLoadOverview(keep)", "// ---- rendering ----") +
    between("const wsLocalDate =", "function wsSetRange(") +
    between("function wsInvalidateSettings()", "function wsSelectSettings(scope)") +
    between("function wsMemberTarget(userId", "function wsOpenDay(") +
    between("function wsDayData()", "function wsSourceLabel(") +
    between("function wsWorkspaceMemberships(me)", "\ninit().catch(") +
    '\nfunction wsIsTeam() { return ws.mode === "team"; }\nfunction wsLoadPage() { return wsLoadOverview(false); }',
    context,
  );
  return { context, $, storage, requests };
}

test("a manager can open and remember either managed team without loading personal tracking", async () => {
  const h = harness();
  await h.context.startWorkspace(me);
  assert.equal(h.context.orgId, "harbor");
  assert.equal(h.$("wsTeamSwitch").classes.has("hidden"), false);
  assert.doesNotMatch(h.$("wsTeam").innerHTML, /worker-only/);
  await h.context.startWorkspace(me, "orchard");
  assert.equal(h.context.orgId, "orchard");
  assert.equal(h.context.ws.mode, "team");
  assert.equal(h.context.ws.overview.members[0].id, "orchard-worker");
  assert.equal(h.context.wsMemberTarget("ben").editUrl, "/api/team/manual-session?organizationId=orchard&userId=ben");
  h.context.ws.day = { userId: "ben", date: "2026-09-01" };
  h.context.ws.memberKey = h.context.wsMemberTarget("ben").key;
  h.context.ws.memberData = { sessions: [{ id: "ben-session" }] };
  assert.equal(h.context.wsDayData().sessions[0].id, "ben-session");
  await h.context.startWorkspace(me, "harbor");
  h.context.ws.day = { userId: "ben", date: "2026-09-01" };
  assert.equal(h.context.wsDayData(), null);
  await h.context.startWorkspace(me, "orchard");
  assert.equal(h.storage.get("clocked:management-team:manager"), "orchard");
  assert.equal(new URL(h.context.location.href).searchParams.get("team"), "orchard");
  assert.ok(h.requests.every((path) => path.startsWith("/api/team/") || path.startsWith("/api/auth/organization/list-invitations?")));
  h.context.location.search = "";
  await h.context.startWorkspace(me);
  assert.equal(h.context.orgId, "orchard");
});

test("invalid, removed and worker-only selections fall back to the primary membership", async () => {
  const h = harness();
  for (const selected of ["unknown", "worker-only"]) {
    await h.context.startWorkspace(me, selected);
    assert.equal(h.context.orgId, "harbor");
  }
  await h.context.startWorkspace(me, "orchard");
  await h.context.startWorkspace({ ...me, orgs: [me.orgs[0]] });
  assert.equal(h.context.orgId, "harbor");
  assert.equal(h.$("wsTeamSwitch").classes.has("hidden"), true);
  await h.context.startWorkspace({ user: { id: "another", email: "another@example.test" }, orgs: [] });
  assert.equal(h.context.orgId, "");
  assert.equal(h.context.ws.mode, "personal");
});

test("a worker in the primary team can manage a second team without changing the primary membership", async () => {
  const h = harness();
  const account = { ...me, orgs: [membership("worker-first", "member", "2026-01-01"), me.orgs[1]] };
  await h.context.startWorkspace(account, "orchard");
  assert.equal(h.context.orgId, "orchard");
  assert.equal(h.context.ws.mode, "team");
  assert.equal(selectPrimaryMembership(account.orgs).organizationId, "worker-first");
});

test("late overview, invitation and policy responses cannot overwrite a newly selected team", async () => {
  const h = harness();
  const oldApi = h.context.api;
  const finish = [];
  h.context.api = (path) => path.includes("organizationId=harbor")
    ? new Promise((resolve) => finish.push(() => resolve({ ok: true, json: async () => path.includes("overview") ? { members: [{ id: "old-worker" }] } : path.includes("list-invitations") ? [{ status: "pending", email: "old@example.test" }] : { policy: { timeout_secs: 900 } } })))
    : oldApi(path);
  const oldWorkspace = h.context.startWorkspace(me, "harbor");
  await h.context.startWorkspace(me, "orchard");
  for (const resolve of finish) resolve();
  await oldWorkspace; await settle();
  assert.equal(h.context.orgId, "orchard");
  assert.equal(h.context.ws.overview.members[0].id, "orchard-worker");
  assert.equal(h.context.ws.pending.length, 0);
  assert.equal(h.context.ws.policy, null);
});


test("the roster separates non-tracking managers without displaying zero hours", () => {
  const elements = new Map();
  const $ = id => { if (!elements.has(id)) elements.set(id, {innerHTML:"",textContent:"",setAttribute(){}}); return elements.get(id); };
  const members = [
    { id:"worker", name:"Ana Ruiz", role:"member", tracking:"tracking", days:[], stats:{recordedDays:2,workedMinutes:960} },
    { id:"manager", name:"Morgan Hale", role:"owner", tracking:"disabled", days:[], stats:{recordedDays:0,workedMinutes:0} },
    { id:"new", name:"Cy Lindqvist", role:"member", tracking:"no_device", days:[], stats:{recordedDays:0,workedMinutes:0} },
  ];
  const context = { $, wsToday:()=>({y:2026,m:10,d:22}), location:{origin:"https://clocked.test"}, ws:{mode:"team",page:"timesheets",expanded:new Set(),query:"",period:"2026-10",overview:{members,today:"2026-10-22",overtimeMode:"disabled"}}, wsArrow:"", wsRenderBottom(){}, wsModel:createWorkspaceModel() };
  runInNewContext(between("const wsEsc =", "const wsArrow =") + between("function wsCurrentPeriod()", "function wsCanEdit()") + between("function wsMembers()", "function wsTrackingLabel(") +
    between("function wsRoleTag(", "function wsPeriodNotice()") + between("function wsPlural(", "function wsStamp(") + between("function wsOvertimeOn()", "function wsTeamFigures(") +
    between("function wsVisibleMembers()", "function wsRenderBottom()") + between("function wsOvertimeLabel(", "function wsMemberDetail("), context);
  context.wsRenderRoster();
  assert.match($("wsRosterBody").innerHTML, /Ana Ruiz/);
  assert.doesNotMatch($("wsRosterBody").innerHTML, /Morgan Hale|Cy Lindqvist|0h 00m/);
  assert.match($("wsUntracked").innerHTML, /Morgan Hale/);
  assert.match($("wsUntracked").innerHTML, /Tracking off/);
  assert.match($("wsUntracked").innerHTML, /No device connected/);
  assert.doesNotMatch($("wsUntracked").innerHTML, /Worked hours|\b0h\b|recorded days/);
  members[1].stats={recordedDays:1,workedMinutes:60};
  context.wsRenderRoster();
  assert.match($("wsRosterBody").innerHTML, /Morgan Hale/, "hours recorded before tracking was turned off stay with the total");
  assert.match($("wsRosterFoot").innerHTML, /17h 00m/);
  members[1].stats={recordedDays:0,workedMinutes:0};
  members[1].tracking="tracking";
  context.wsRenderRoster();
  assert.match($("wsRosterBody").innerHTML, /Morgan Hale/);
  assert.doesNotMatch($("wsUntracked").innerHTML, /Morgan Hale/);
});

test("tracking already in the account response is shown without another request", async () => {
  const elements = new Map(), requests = [];
  const $ = (id) => { if (!elements.has(id)) elements.set(id, {}); return elements.get(id); };
  const context = { $, ws: { me: { manager: true } }, api: async (path) => {
    requests.push(path);
    return { ok: true, json: async () => ({ status: "no_device" }) };
  } };
  runInNewContext(between("function wsTrackingLabel(status)", '$("trackMyTime").addEventListener'), context);
  await context.wsRefreshTracking({ status: "tracking" });
  assert.deepEqual(requests, []);
  assert.equal($("trackMyTime").checked, true);
  assert.equal($("trackingStatus").textContent, "Cloud sync enabled");
  await context.wsRefreshTracking();
  assert.deepEqual(requests, ["/api/tracking"]);
  assert.equal($("trackMyTime").disabled, true);
  assert.equal(context.ws.me.tracking.status, "no_device");
  assert.match(script, /wsRefreshTracking\(me\.tracking\)/);
});
