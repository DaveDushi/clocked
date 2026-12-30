import { PROJECT_SCRIPT } from "./workspace-projects.js";
import { createWorkspaceModel } from "./workspace-model.js";
import { selectPrimaryMembership } from "./memberships.js";

// Inline client for the signed-in workspace. It shares the dashboard script's scope
// (api, $, createTimesheetView, the org globals and the retained settings handlers).
// Written as plain string-built JS like the rest of the dashboard: no backticks.
export const WORKSPACE_SCRIPT = "const wsModel = (" + createWorkspaceModel.toString() + ")();\n" +
  "const wsPrimaryMembership = (" + selectPrimaryMembership.toString() + ");\n" + String.raw`
const ws = {
  version: 0, rosterPage: 0, untrackedPage: 0,
  weekStates: new Map(), suppressClick: false, range: null, months: new Map(), monthOwner: "", loadedAt: 0, delivery: null, annual: null, annualError: "", annualVersion: 0, annualLoading: false, annualKey: "",
  me: null, mode: "personal", page: "timesheets", period: "", query: "", expanded: new Set(),
  scope: "all", sort: "worked", overview: null, overviewError: "", overviewVersion: 0,
  personal: null, personalError: "", memberData: null, memberKey: "", pending: null, policy: undefined,
  day: null, edit: null, send: null, busy: false, messageTarget: "", sheetId: "", sheetDay: "", settingsMember: ""
};
const wsEsc = (value) => String(value == null ? "" : value).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const wsArrow = "<svg class='icon' viewBox='0 0 24 24' fill='none' stroke='currentColor' stroke-width='1.5' aria-hidden='true'><path d='m9 5 7 7-7 7'/></svg>";
const BREAK_NOTE = "Breaks are gaps of 2 minutes or more between recorded sessions on the same day. Overnight time is excluded. A gap shows how recording stopped, not why someone was away.";

function wsToday() { const now = new Date(); return { y: now.getFullYear(), m: now.getMonth() + 1, d: now.getDate() }; }
function wsCurrentPeriod() { const t = wsToday(); return wsModel.period(t.y, t.m); }
function wsIsTeam() { return ws.mode === "team"; }
function wsCanEdit() { return ws.mode !== "worker" || workPermission() === "full"; }
function wsCanAdd() { return wsCanEdit() || workPermission() === "add_only"; }
function workPermission() {
  const work = ws.me.work;
  if (!work) return ws.me.editPermission;
  const team = ws.workFilter ?? work.active;
  return team ? work.teams.find(t=>t.id === team)?.permission : "full";
}
function wsMembers() { return ws.page === "stats" && ws.annual && wsIsTeam() ? ws.annual.members : ws.overview ? ws.overview.members : []; }
function wsMember(id) { return wsMembers().find((m) => m.id === id) || null; }
function wsTrackingLabel(status) {
  return status === "tracking" ? "Cloud sync enabled" : status === "disabled" ? "Cloud sync paused" : "No device connected";
}
async function wsRefreshTracking(known) {
  if (!ws.me || !ws.me.manager) return;
  if (!known) {
    const r = await api("/api/tracking");
    if (!r.ok) return;
    known = await r.json();
  }
  ws.me.tracking = known;
  $("trackMyTime").checked = ws.me.tracking.status === "tracking";
  $("trackMyTime").disabled = ws.me.tracking.status === "no_device";
  $("trackingStatus").textContent = wsTrackingLabel(ws.me.tracking.status);
}
$("trackMyTime").addEventListener("change", async () => {
  const input = $("trackMyTime"); input.disabled = true;
  try {
    const r = await api("/api/tracking", { method: "POST", body: JSON.stringify({ enabled: input.checked }) });
    if (!r.ok) throw new Error("Could not save tracking preference.");
    $("trackingMsg").textContent = "Saved.";
    await wsRefreshTracking();
    if (wsIsTeam()) await wsLoadOverview(true);
  } catch (error) {
    $("trackingMsg").textContent = error.message || "Could not save tracking preference.";
    input.checked = ws.me.tracking && ws.me.tracking.status === "tracking";
  } finally { input.disabled = ws.me.tracking && ws.me.tracking.status === "no_device"; }
});
new MutationObserver(() => { wsRefreshTracking().catch(() => {}); }).observe($("tokenList"), { childList: true });
function wsRoleTag(role) {
  const roles = String(role || "").split(",").map((r) => r.trim());
  return roles.includes("owner") ? "Owner" : roles.includes("admin") ? "Manager" : "";
}

/** "Today" in the timezone the server used for the loaded month. */
function wsDataToday() {
  if (wsIsTeam() && ws.overview) return ws.overview.today;
  if (ws.personal && ws.personal.today) return ws.personal.today;
  const t = wsToday();
  return wsModel.period(t.y, t.m) + "-" + wsModel.pad(t.d);
}
function wsPeriodNotice() {
  return ws.period === wsCurrentPeriod()
    ? "<p class='ws-notice'>" + wsEsc(wsModel.monthLabel(ws.period).split(" ")[0]) + " is not over yet. This sends the time recorded up to " + wsEsc(wsModel.dayLabel(wsDataToday())) + ".</p>" : "";
}

// ---- dialogs: native modal dialogs trap focus; the stack restores it on close ----
const wsDialogs = [];
function wsFocusFirst(dialog) {
  const target = dialog.querySelector("[data-autofocus]") ||
    Array.from(dialog.querySelectorAll("input:not([type=hidden]):not([disabled]), select:not([disabled]), textarea, button:not([disabled]):not([data-close], .ws-step, .ws-settings-help button)"))
      .find((el) => el.getClientRects().length) || dialog.querySelector("[data-close]");
  if (target) target.focus({ preventScroll: true });
}
function wsOpenDialog(id, opener) {
  const dialog = $(id);
  if (dialog.open) { wsFocusFirst(dialog); return; }
  const from = opener || document.activeElement;
  wsDialogs.push({ id, opener: from, key: from && from.dataset ? from.dataset.key || "" : "" });
  dialog.showModal();
  wsFocusFirst(dialog);
}
function wsCloseDialog(id) { const dialog = $(id); if (dialog && dialog.open) dialog.close(); }
function wsRestoreFocus(frame) {
  if (frame.opener && frame.opener.isConnected && frame.opener.getClientRects().length) { frame.opener.focus({ preventScroll: true }); return; }
  const keyed = frame.key ? document.querySelector("#workspace [data-key='" + frame.key.replace(/'/g, "") + "']") : null;
  if (keyed) { keyed.focus({ preventScroll: true }); return; }
  const top = wsDialogs.length ? $(wsDialogs[wsDialogs.length - 1].id) : null;
  if (top) wsFocusFirst(top); else $("wsMain").focus({ preventScroll: true });
}
document.querySelectorAll("#workspace dialog").forEach((dialog) => {
  dialog.addEventListener("click", (event) => {
    if (event.target === dialog || event.target.closest("[data-close]")) dialog.close();
  });
  dialog.addEventListener("close", () => {
    const index = wsDialogs.findIndex((frame) => frame.id === dialog.id);
    if (index < 0) return;
    const frame = wsDialogs.splice(index, 1)[0];
    if (dialog.id === "dlgDay") ws.day = null;
    if (dialog.id === "dlgEdit") { ws.edit = null; ws.messageTarget = ""; if (!$("dlgDay").open) ws.day = null; }
    if (dialog.id === "dlgSheet") { ws.sheetId = ""; ws.sheetDay = ""; }
    wsRestoreFocus(frame);
  });
});
function wsDialogHead(id, title) {
  return "<div class='ws-dialog-head'><h2 id='" + id + "'>" + wsEsc(title) + "</h2><button type='button' class='text-button' data-close aria-label='Close'>&times;</button></div>";
}
function wsFeedback(id, text, kind) {
  const el = $(id);
  if (!el) return false;
  el.textContent = text || "";
  el.className = "ws-feedback" + (text ? " " + (kind || "err") : "");
  return true;
}

// ---- data ----
const personalView = createTimesheetView({
  request: api,
  loading(target, retained) {
    target.months = wsIsTeam() ? null : wsMonthCache();
    if (retained) return;
    ws.personal = null; ws.personalError = "";
    wsRender();
  },
  render(data, target) {
    ws.personal = data; ws.personalError = "";
    if (target.months) wsKeepMonth(target.months, target.period, data);
    wsRender(); wsRefreshDay();
  },
  selection() {},
  busy(pending) { ws.busy = pending; wsSyncBusy(); },
  message(text, retry) { wsRouteMessage(text, retry, false); }
});
const memberView = createTimesheetView({
  request: api,
  loading(target, retained) {
    if (retained) return;
    ws.memberData = null; ws.memberKey = target.key;
    wsRefreshDay();
  },
  render(data, target) { ws.memberData = data; ws.memberKey = target.key; wsRefreshDay(); },
  selection() {},
  busy(pending) { ws.busy = pending; wsSyncBusy(); },
  message(text, retry) { wsRouteMessage(text, retry, true); }
});
function wsSyncBusy() {
  document.querySelectorAll("#workspace [data-edit-control]").forEach((el) => { el.disabled = ws.busy || el.dataset.blocked === "1"; });
}
function wsRouteMessage(text, retry, team) {
  if (!text) { if (ws.messageTarget) wsFeedback(ws.messageTarget, ""); return; }
  const kind = text === "Saved." ? "ok" : "err";
  if (ws.messageTarget && wsFeedback(ws.messageTarget, text, kind)) return;
  if (ws.day && wsFeedback("dayMsg", text, kind)) return;
  if (!team && !ws.personal && kind === "err") { ws.personalError = text; ws.personalRetry = retry; wsRender(); }
}

function workQuery(prefix) {
  return ws.workFilter == null ? "" : prefix + "work=" + encodeURIComponent(ws.workFilter);
}
function workOptions(teams) {
  return teams.concat([{id:"",name:"Personal"}]).map(t => "<option value='" + wsEsc(t.id) + "'>" + wsEsc(t.name) + "</option>").join("");
}
function showWork(me) {
  const work = me.work;
  ws.workFilter = null;
  if (!work?.teams.length) { wsShow("workBar", false); return; }
  const name = work.teams.find(t => t.id === work.active)?.name || "Personal";
  // One team and nothing unusual: the switch stays in the account menu.
  wsShow("workBar", work.teams.length > 1 || !work.active || work.mixed);
  $("workActive").textContent = name;
  $("workFilterLabel").hidden = wsIsTeam();
  $("workFilter").innerHTML = "<option value='*'>All my hours</option>" + workOptions(work.teams);
  const hours = new URLSearchParams(location.search).get("hours");
  if (!wsIsTeam() && hours !== null && (hours === "personal" || work.teams.some(t => t.id === hours))) {
    ws.workFilter = hours === "personal" ? "" : hours;
    $("workFilter").value = ws.workFilter;
  }
  const joined = joinedOrganization;
  if (location.hash === "#work" || joined) {
    history.replaceState({}, "", location.pathname + location.search);
    $("workOpen").click();
    if (joined && work.teams.some(t=>t.id === joined)) {
      joinedOrganization = "";
      $("workTarget").value = $("workTo").value = joined;
      if (work.active === joined) $("workFrom").value = "";
      resetMove();
      $("workMsg").textContent = "You joined " + $("workTarget").selectedOptions[0].text + ". Choose a start date below if you need to move earlier hours.";
      $("workHistory").open = true;
    }
  }
}
$("workFilter").onchange = () => {
  ws.workFilter = $("workFilter").value === "*" ? null : $("workFilter").value;
  ws.personal = null; ws.annualKey = ""; ws.annual = null;
  wsSyncUrl(true);
  personalView.clear(true); wsRender(); wsLoadPage();
};
let workRevision = "";
function resetMove() {
  workRevision = "";
  $("workReview").textContent = "Review move";
  $("workMsg").textContent = "";
  const source = ws.me.work.teams.find(t => t.id === $("workFrom").value);
  $("workLeave").disabled = !source || source.role.split(",").includes("owner");
  $("workLeaveHint").hidden = !source || !$("workLeave").disabled;
  if ($("workLeave").disabled) $("workLeave").checked = false;
}
$("workMove").oninput = resetMove;
$("workOpen").onclick = () => {
  const {teams,active} = ws.me.work;
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  for (const id of ["workTarget","workFrom","workTo"]) $(id).innerHTML = workOptions(teams);
  $("workTarget").value = $("workFrom").value = active;
  $("workTo").value = teams.find(t=>t.id !== active)?.id || "";
  $("workDate").max = $("workDate").value = new Date().toLocaleDateString("sv-SE");
  $("workZone").textContent = "From midnight in " + zone + ".";
  $("workLeave").checked = false;
  $("workHistory").open = false;
  resetMove(); wsOpenDialog("dlgWork",$("workOpen"));
};
async function changeWork(body) {
  $("workReview").disabled = $("workSwitch").disabled = true;
  try {
    const response = await api("/api/work",{method:"POST",body:JSON.stringify(body)});
    const data = await response.json();
    if (!response.ok) throw new Error(data.error || "Could not change teams.");
    if (body.action !== "preview") { location.reload(); return; }
    workRevision = data.revision;
    const next = ws.me.work.teams.find(team => team.id === data.active)?.name || "Personal";
    $("workMsg").textContent = "Move " + wsModel.duration(data.minutes) + " of synced time from " + $("workFrom").selectedOptions[0].text + " to " + $("workTo").selectedOptions[0].text + " starting " + body.date + (body.leave ? " and leave the previous team?" : " and keep current memberships?") + " Active afterward: " + next + "." + (data.note ? " " + data.note : "");
    $("workReview").textContent = "Confirm move";
  } catch (e) { resetMove(); $("workMsg").textContent = e.message; }
  finally { $("workReview").disabled = $("workSwitch").disabled = false; }
}
$("workSwitch").onclick = () => changeWork({action:"switch",to:$("workTarget").value,expected:ws.me.work.active});
$("workMove").onsubmit = event => {
  event.preventDefault();
  changeWork({action:workRevision ? "apply" : "preview",revision:workRevision,from:$("workFrom").value,to:$("workTo").value,
    date:$("workDate").value,zone:Intl.DateTimeFormat().resolvedOptions().timeZone,leave:$("workLeave").checked});
};

function wsLoadPage() {
  ws.loadedAt = Date.now();
  if (ws.page === "stats") return wsLoadYear();
  // A month seen in the last hour of this visit is shown at once, then replaced by the answer.
  const seen = wsMonthCache().get(ws.period), kept = seen && Date.now() - seen.at < 3600000 ? seen.data : null;
  if (wsIsTeam()) {
    if (kept && ws.overview?.period !== ws.period) { ws.overview = kept; ws.overviewError = ""; wsRender(); }
    return wsLoadOverview(!!ws.overview && ws.overview.period === ws.period);
  }
  if (kept && ws.personal?.period !== ws.period) { ws.personal = kept; ws.personalError = ""; wsRender(); }
  return personalView.load({
    key: ws.me.user.id + ":" + ws.period, period: ws.period, label: ws.me.user.email,
    hoursUrl: "/api/hours?period=" + ws.period + workQuery("&"), editUrl: "/api/manual-session" + workQuery("?")
  }, kept);
}
/** Load every month the selected Stats dates touch. Months already loaded, here or for the timesheet, are reused. */
async function wsLoadYear(force) {
  if (force) ws.months = new Map();
  const range = wsRangeDates(), cache = wsMonthCache();
  const key = ws.monthOwner + ":" + range.start + ":" + range.end;
  const periods = [];
  for (let period = range.start.slice(0, 7); period <= range.end.slice(0, 7); period = wsModel.shiftPeriod(period, 1)) periods.push(period);
  const missing = periods.filter((period) => !cache.has(period) || wsMonthExpired(period, cache.get(period)));
  // Totals already shown are still added up again: the timesheet may have reloaded one of their months.
  if (!force && ws.annualKey === key && ws.annualLoading) return;
  const version = ++ws.annualVersion;
  const team = wsIsTeam(), organization = orgId;
  ws.annualKey = key; ws.annualError = "";
  if (missing.length) { ws.annual = null; ws.annualLoading = true; wsRender(); }
  let next = 0;
  try {
    const loaded = await Promise.allSettled(Array.from({ length: 4 }, async () => {
      while (next < missing.length && version === ws.annualVersion) {
        const period = missing[next++];
        const response = await api(team ? "/api/team/overview?organizationId=" + encodeURIComponent(organization) + "&period=" + period : "/api/hours?period=" + period + workQuery("&"));
        if (!response.ok) throw new Error("Could not load " + period);
        wsKeepMonth(cache, period, await response.json());
      }
    }));
    if (loaded.some((result) => result.status === "rejected")) throw new Error("Incomplete range");
    if (version !== ws.annualVersion) return;
    const results = periods.map((period) => cache.get(period).data);
    if (team) {
      const byId = new Map();
      for (const month of [...results].reverse()) for (const member of month.members) {
        if (!byId.has(member.id)) byId.set(member.id, { ...member, days: [], enteredSessions: 0 });
        const target = byId.get(member.id);
        target.days.push(...member.days); target.enteredSessions += member.enteredSessions;
      }
      const members = Array.from(byId.values()).map((member) => ({ ...member, days: member.days.sort((a, b) => a.date.localeCompare(b.date)) }));
      ws.annual = { members, today: results.at(-1).today, overtimeMode: results.at(-1).overtimeMode };
    } else {
      const days = results.flatMap((month) => month.recordedDays || []).map((day) => ({ ...day, breakCount: day.breaks.length })).sort((a, b) => a.date.localeCompare(b.date));
      ws.annual = { days, today: results.at(-1).today };
    }
  } catch {
    if (version !== ws.annualVersion) return;
    ws.annualError = "Could not load these dates. Check your connection and try again.";
  } finally {
    if (version === ws.annualVersion) { ws.annualLoading = false; wsRender(); if (ws.annual) wsRefreshSheet(); }
  }
}

async function wsLoadOverview(keep) {
  const version = ++ws.overviewVersion, cache = wsMonthCache(), period = ws.period;
  if (!keep) { ws.overview = null; ws.overviewError = ""; wsRender(); }
  try {
    const response = await api("/api/team/overview?organizationId=" + encodeURIComponent(orgId) + "&period=" + period);
    const data = await response.json().catch(() => ({}));
    if (version !== ws.overviewVersion) return;
    if (!response.ok) throw new Error(data.error || "Could not load team timesheets.");
    ws.overview = data; ws.overviewError = "";
    wsKeepMonth(cache, period, data);
    memberCount = data.members.length;
  } catch (error) {
    if (version !== ws.overviewVersion) return;
    ws.overviewError = "Could not load team timesheets. Check your connection and try again.";
    if (!keep) ws.overview = null;
  }
  wsRender();
  if (ws.page === "timesheets") wsRefreshSheet();
}
/**
 * The months loaded for this account, team and filter. When hours change the map is replaced,
 * never emptied, so a request sent before the change can only write to the old one.
 */
function wsMonthCache() {
  const owner = ws.me.user.id + ":" + orgId + ":" + (ws.workFilter ?? "*");
  if (ws.monthOwner !== owner) { ws.months = new Map(); ws.monthOwner = owner; }
  return ws.months;
}
function wsKeepMonth(cache, period, data) { cache.set(period, { at: Date.now(), data }); }
/** Computers still add time to the current month, and late to the last one. Older months only change when someone edits them elsewhere. */
function wsMonthExpired(period, month) {
  return Date.now() - month.at >= (period >= wsModel.shiftPeriod(wsCurrentPeriod(), -1) ? 300000 : 3600000);
}
async function wsLoadPending() {
  const version = ws.version;
  try {
    const response = await api("/api/auth/organization/list-invitations?organizationId=" + encodeURIComponent(orgId));
    const data = await response.json();
    if (version !== ws.version) return;
    if (!response.ok) throw new Error();
    const list = Array.isArray(data) ? data : (data.invitations || []);
    ws.pending = list.filter((inv) => inv.status === "pending" && (!inv.expiresAt || new Date(inv.expiresAt) > new Date()));
  } catch { if (version !== ws.version) return; ws.pending = null; }
  if (ws.page === "timesheets") wsRenderPendingSteps();
  wsRenderPending();
}
/** The setup card counts a sent invitation as done, so redraw it once invitations are known. */
function wsRenderPendingSteps() {
  wsRenderBottom();
  if (wsIsTeam() && ws.overview && document.querySelector("#wsMain .ws-setup")) wsRender();
}
async function wsLoadPolicy() {
  const version = ws.version;
  try {
    const response = await api("/api/team/inactivity?organizationId=" + encodeURIComponent(orgId));
    const data = await response.json();
    if (version !== ws.version) return;
    if (!response.ok) throw new Error();
    ws.policy = data.policy || null;
  } catch { if (version !== ws.version) return; ws.policy = undefined; }
  $("inactivitySummary").textContent = ws.policy === undefined ? "Could not load the team policy"
    : ws.policy ? "Team limit: " + Math.round(ws.policy.timeout_secs / 60) + " minutes without input" : "Each computer uses its own setting";
  if (ws.page === "stats") wsRender();
}

/** Recipients and the automatic send, shown beside the hours they apply to. */
async function wsLoadDelivery() {
  const version = ws.version;
  const team = wsIsTeam() || (ws.mode === "personal" && !!orgId);
  try {
    const response = await api(team ? "/api/team/settings?organizationId=" + encodeURIComponent(orgId) : "/api/settings");
    const data = await response.json();
    if (version !== ws.version || !response.ok || !data.recipients) return;
    ws.delivery = { ...data, set: data.recipients.length > 0, recipients: data.recipients.length ? data.recipients : data.defaultRecipients || [] };
  } catch { return; }
  if (ws.page === "timesheets") wsRender();
}

// ---- URL state ----
/** The address holds the whole view, so reload, bookmarks and Back all return to it. */
function wsSyncUrl(push) {
  const url = new URL(location.href);
  const set = (key, value) => { if (value) url.searchParams.set(key, value); else url.searchParams.delete(key); };
  set("team", wsIsTeam() ? orgId : ws.me.work?.teams.length && !orgId ? "@mine" : "");
  set("view", ws.page === "stats" ? "stats" : "");
  // No month in the address means "now", so an old link never opens on a past month by accident.
  set("month", ws.page === "timesheets" && ws.period !== wsCurrentPeriod() ? ws.period : "");
  set("hours", ws.workFilter == null ? "" : ws.workFilter || "personal");
  const range = ws.range || {};
  set("range", ws.page !== "stats" || !range.preset || range.preset === "30" ? "" : range.preset === "custom" ? range.start + "_" + range.end : range.preset);
  set("person", ws.page === "stats" ? (ws.scope !== "all" ? ws.scope : "") : wsIsTeam() ? Array.from(ws.expanded)[0] || "" : "");
  set("sort", ws.page === "stats" && ws.sort !== "worked" ? ws.sort : "");
  url.searchParams.delete("year");
  const next = url.pathname + url.search;
  if (push && next !== location.pathname + location.search) history.pushState({}, "", next);
  else history.replaceState({}, "", next);
}

// ---- rendering ----
const wsChevron = (left) => "<svg class='icon' viewBox='0 0 24 24' fill='none' stroke='currentColor' stroke-width='1.75' stroke-linecap='round' stroke-linejoin='round' aria-hidden='true'><path d='" + (left ? "m15 5-7 7 7 7" : "m9 5 7 7-7 7") + "'/></svg>";
function wsMonthSelect() {
  const t = wsToday(), current = ws.period === wsCurrentPeriod();
  return "<div class='ws-monthnav'><button type='button' data-action='month-step' data-step='-1' data-key='month-back' aria-label='Previous month'>" + wsChevron(true) + "</button>" +
    "<select class='ws-month' data-role='month' aria-label='Month'>" +
    wsModel.monthOptions(t, 36, ws.period).map((o) => "<option value='" + o.value + "'" + (o.value === ws.period ? " selected" : "") + ">" + wsEsc(o.label) + "</option>").join("") +
    "</select><button type='button' data-action='month-step' data-step='1' data-key='month-next' aria-label='Next month'" + (current ? " disabled" : "") + ">" + wsChevron(false) + "</button>" +
    (current ? "" : "<button type='button' class='text-button' data-action='month-now' data-key='month-now'>Go to this month</button>") + "</div>";
}
function wsShowMonth(period) {
  if (!period || period > wsCurrentPeriod() || period === ws.period) return;
  ws.period = period;
  ws.attention = false;
  ws.memberData = null; ws.memberKey = "";
  wsSyncUrl(true);
  if (wsIsTeam()) { ws.overview = null; ws.overviewError = ""; }
  wsLoadPage();
  if (document.activeElement === document.body) document.querySelector("#wsMain [data-role='month']").focus({ preventScroll: true });
}
function wsFigure(label, value, hint, tone) {
  return "<div class='ws-figure" + (tone ? " " + tone : "") + "'><span>" + wsEsc(label) + "</span><strong class='mono'>" + value + "</strong><small>" + hint + "</small></div>";
}
function wsPlural(count, one, many) { return count + " " + (count === 1 ? one : many || one + "s"); }
function wsStamp(iso) {
  return new Intl.DateTimeFormat("en-US", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(new Date(iso));
}
/** One sentence on where these hours go next. */
function wsDeliveryText() {
  const d = ws.delivery;
  if (!d) return "";
  const who = "<b>" + wsEsc(d.recipients.join(", ") || "nobody yet") + "</b>";
  if (!Number(d.sendDay)) return "Timesheets go to " + who + " when " + (ws.mode === "worker" ? "a manager sends them." : "you send them. Automatic email is off.");
  let now;
  try { now = wsModel.zonedParts(new Date().toISOString(), d.sendTimezone || "UTC"); } catch { return ""; }
  const next = wsModel.nextSend({ day: Number(d.sendDay), time: d.sendTime, frequency: d.sendFrequency, startDate: d.sendStartDate }, now);
  // On an earlier month, only say something when the coming email is about that month.
  if (!next || (ws.period !== wsCurrentPeriod() && next.period !== ws.period)) return "";
  const zone = d.sendTimezone && d.sendTimezone !== Intl.DateTimeFormat().resolvedOptions().timeZone ? " (" + d.sendTimezone + ")" : "";
  const range = wsModel.deliveryRange(next.date, d.sendFrequency);
  const label = next.period ? wsModel.monthLabel(next.period) : d.sendFrequency === "weekly" ? "The last seven days"
    : wsModel.dayLabel(range.start) + " – " + wsModel.dayLabel(range.end);
  return wsEsc(label) + " will be emailed to " + who + " on " + wsEsc(wsModel.dayLabel(next.date)) + " at " + wsEsc(d.sendTime + zone) + ".";
}
function wsState(text, error, retry) {
  return "<div class='ws-state' role='status'>" + (error ? "<span class='err'>" + wsEsc(error) + "</span><button type='button' data-action='" + retry + "'>Try again</button>" : wsEsc(text)) + "</div>";
}
function wsRender() {
  document.querySelectorAll("#workspace .ws-nav button").forEach((button) => {
    if (button.dataset.page === ws.page) button.setAttribute("aria-current", "page"); else button.removeAttribute("aria-current");
  });
  const main = $("wsMain");
  document.title = (ws.page === "stats" ? "Stats" : wsIsTeam() ? "Team" : "My timesheet") + " - clocked";
  const oldChart = main.querySelector(".ws-chart-scroll");
  const oldWindow = oldChart ? oldChart.dataset.window : "", oldLeft = oldChart ? oldChart.scrollLeft : 0;
  const scrollY = window.scrollY;
  const focusKey = document.activeElement && main.contains(document.activeElement) ? document.activeElement.dataset.key || document.activeElement.dataset.role || "" : "";
  const caret = focusKey === "search" ? [document.activeElement.selectionStart, document.activeElement.selectionEnd] : null;
  main.innerHTML = ws.page === "stats" ? wsStatsHtml() : wsIsTeam() ? wsTeamHtml() : wsPersonalHtml();
  if (ws.page === "timesheets" && wsIsTeam() && ws.overview) wsRenderRoster();
  const chart = main.querySelector(".ws-chart-scroll");
  if (chart) { chart.scrollLeft = oldWindow === chart.dataset.window ? oldLeft : chart.scrollWidth; chart.dataset.width = chart.clientWidth; }
  window.scrollTo(0, scrollY);
  if (focusKey) {
    const again = Array.from(main.querySelectorAll("[data-key], [data-role]")).find((el) => (el.dataset.key === focusKey || el.dataset.role === focusKey) && !el.disabled);
    (again || main).focus({ preventScroll: true });
    if (again && caret && caret[0] != null) again.setSelectionRange(caret[0], caret[1]);
  }
}

// Team timesheets
const dutyKinds = { callup: "Call-up order", notice: "Emergency service confirmation", completion: "Form 3010", other: "Other document" };
function wsDutyFiles(files) {
  if (!files?.length) return "";
  return "<div class='ws-duty-files'><strong>Payroll attachments</strong>" + files.map(file =>
    "<div><a href='/api/tzav8/document?id=" + encodeURIComponent(file.id) + "' download>" +
    wsEsc(dutyKinds[file.kind]) + " / " + wsEsc(file.filename) + "</a></div>"
  ).join("") + "</div>";
}
const dutyEditor = (() => {
  const form = $("dutyForm"), fields = $("dutyFields"), picker = $("dutyPick");
  const start = $("dutyStart"), end = $("dutyEnd"), period = $("dutyPeriod");
  const hints = { callup: "Before service · <bdi>צו קריאה</bdi>", notice: "During service · <bdi>אישור שמ״פ חירום</bdi>", completion: "After release · <bdi>טופס 3010</bdi>", other: "" };
  const instructions = {
    callup: "Use the order your unit sent you. If you need another copy, contact your unit. This shows planned dates only.",
    notice: "Sign in to the IDF reserves portal. Under My call-ups (<bdi>הזימונים שלי</bdi>), choose <bdi>אישור שמ״פ חירום</bdi> to download proof of active service.",
    completion: "After release, select <bdi>טופס 3010</bdi> in the IDF reserves portal. Enter your actual service dates, then download the certificate.",
    other: "Ask payroll which supporting document they need. Upload only the requested file. Clocked does not file a National Insurance claim.",
  };
  function help(key, label) {
    const id = "duty-tip-" + key;
    return "<button type='button' class='duty-info' aria-label='Help with " + label + "' aria-describedby='" + id + "'>" +
      "<svg width='16' height='16' viewBox='0 0 20 20' fill='none' stroke='currentColor' stroke-width='1.6' stroke-linecap='round' aria-hidden='true'><circle cx='10' cy='10' r='8'/><path d='M10 9.5v4M10 6.4v.2'/></svg></button>" +
      "<span class='duty-tip' role='tooltip' id='" + id + "' hidden>" + instructions[key] + "</span>";
  }
  let activeHelp = null;
  function hideHelp() {
    if (!activeHelp) return;
    activeHelp.nextElementSibling.hidden = true;
    activeHelp = null;
  }
  function showHelp(button) {
    hideHelp();
    activeHelp = button;
    const tip = button.nextElementSibling;
    tip.hidden = false;
    const row = button.closest(".duty-row").getBoundingClientRect();
    const icon = button.getBoundingClientRect();
    const center = icon.left + icon.width / 2 - row.left;
    const left = Math.max(0, Math.min(center - tip.offsetWidth / 2, row.width - tip.offsetWidth));
    tip.style.left = left + "px";
    tip.style.setProperty("--pointer", center - left + "px");
    tip.classList.toggle("below", icon.top - tip.offsetHeight < form.getBoundingClientRect().top + form.parentElement.scrollTop);
  }
  $("dutyFiles").onpointerover = event => {
    const button = event.target.closest(".duty-info");
    if (button && event.pointerType === "mouse" && button !== activeHelp) showHelp(button);
  };
  $("dutyFiles").onpointerout = event => {
    if (activeHelp && event.pointerType === "mouse" && !activeHelp.closest(".duty-row").contains(event.relatedTarget)) hideHelp();
  };
  $("dutyFiles").onfocusin = event => {
    if (event.target.matches(".duty-info:focus-visible")) showHelp(event.target);
  };
  $("dutyFiles").onfocusout = hideHelp;
  $("dlgDuty").onpointerdown = event => {
    if (!event.target.closest(".duty-info, .duty-tip")) hideHelp();
  };
  $("dlgDuty").onkeydown = event => {
    if (activeHelp && event.key === "Escape") { event.preventDefault(); event.stopPropagation(); hideHelp(); }
  };
  const dates = new Intl.DateTimeFormat("en-GB", { day:"numeric", month:"short", year:"numeric", timeZone:"UTC" });
  let ranges = [], current = null, queued = [], kind, workweek = "", busy = false;
  function message(text, style) {
    wsFeedback("dutyMsg", text, style);
    if (text && style !== "pending") $("dutyMsg").scrollIntoView({ block:"nearest" });
  }
  function summary() {
    const days = current?.weekdays || workweek;
    const from = current ? Date.parse(current.start) : start.valueAsNumber;
    const to = current ? Date.parse(current.end) : end.valueAsNumber;
    const length = 1 + (to - from) / 86400000;
    const caption = $("dutySummary");
    caption.textContent = "Only workdays are marked. Hours worked count separately.";
    if (!(length > 0) || !days) return;
    const first = new Date(from).getUTCDay();
    let count = Math.floor(length / 7) * days.length;
    for (let i = 0; i < length % 7; i++) {
      if (days.includes(String((first + i) % 7 || 7))) count++;
    }
    caption.innerHTML = "<strong>" + count + (count === 1 ? " workday" : " workdays") + "</strong> in this period. Hours worked count separately.";
  }
  function files() {
    hideHelp();
    $("dutyFiles").innerHTML = Object.entries(dutyKinds).map(([key, label]) => {
      const saved = (current?.documents || []).filter(d => d.kind === key);
      const pending = queued.filter(d => d.kind === key);
      const hint = hints[key];
      return "<div class='duty-row'><div><div class='duty-label'>" + label + help(key, label) + "</div>" + (hint ? "<small>" + hint + "</small>" : "") +
        "</div><button type='button' data-pick='" + key + "' aria-label='Add " + label + "'>+ Add</button></div>" +
        saved.map(d => "<div class='duty-file'><a download href='/api/tzav8/document?id=" + encodeURIComponent(d.id) + "'>" + wsEsc(d.filename) +
          "</a><button type='button' class='text-button' data-delete='" + wsEsc(d.id) + "'>Delete</button></div>").join("") +
        pending.map(d => "<div class='duty-file'><span>" + wsEsc(d.file.name) +
          "<small>Ready to upload</small></span><button type='button' class='text-button' data-drop='" + queued.indexOf(d) + "'>Remove</button></div>").join("");
    }).join("");
    $("dutySave").textContent = !current ? "Save period" : queued.length ? "Upload " + queued.length + (queued.length === 1 ? " file" : " files") : "Done";
    $("dutyBack").hidden = !!current && !queued.length;
    $("dutyRemove").hidden = !current || !!queued.length;
    $("dutyNew").disabled = period.disabled = !!queued.length;
  }
  function show(range) {
    current = range || null;
    $("dutyHistory").hidden = !current;
    $("dutyDates").hidden = !!current;
    start.disabled = end.disabled = !!current;
    start.value = end.value = end.min = "";
    period.innerHTML = ranges.map((r, i) => "<option value='" + i + "'>" + dates.formatRange(new Date(r.start), new Date(r.end)) + "</option>").join("");
    period.value = String(ranges.indexOf(current));
    summary(); files();
  }
  async function request(path, options) {
    const response = await fetch("/api/tzav8" + path, options);
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || "Could not update reserve duty.");
    return result;
  }
  async function run(task) {
    if (busy) return;
    busy = fields.disabled = true;
    message("Please wait...", "pending");
    let changed = false;
    try {
      const notice = await task(() => { changed = true; });
      message(notice, "ok");
    } catch (error) {
      message((changed ? "Saved changes so far. " : "") + error.message, "err");
    } finally {
      busy = fields.disabled = false;
      if (changed) {
        ws.annualKey = ""; ws.months = new Map();
        if (wsIsTeam()) { ws.memberKey = ""; wsLoadOverview(true); }
        else wsLoadPage();
      }
    }
  }
  function mutate(method, range) {
    return request("", { method, headers:{"content-type":"application/json"}, body:JSON.stringify({start:range.start,end:range.end}) });
  }
  start.onchange = () => {
    end.min = start.value;
    if (end.value < start.value) end.value = start.value;
    summary();
  };
  end.onchange = summary;
  period.onchange = () => { message(""); show(ranges[Number(period.value)]); };
  $("dutyNew").onclick = () => { message(""); show(null); start.focus(); };
  $("dutyBack").onclick = () => {
    queued = []; message("");
    if (ranges.length) show(current || ranges[0]); else wsCloseDialog("dlgDuty");
  };
  $("dutyRemove").onclick = () => {
    if (!confirm("Delete this period and all its documents? Worked hours will stay on your timesheet.")) return;
    run(async changed => {
      ranges = await mutate("DELETE", current);
      changed(); show(ranges[0]); return "Period deleted.";
    });
  };
  $("dutyFiles").onclick = event => {
    const button = event.target.closest("button");
    if (!button) return;
    const action = button.dataset;
    if (button.classList?.contains("duty-info")) {
      if (activeHelp === button && event.pointerType === "touch") hideHelp();
      else showHelp(button);
      return;
    }
    if (action.pick) { kind = action.pick; picker.value = ""; picker.click(); }
    if (action.drop !== undefined) { queued.splice(Number(action.drop), 1); message(""); files(); }
    if (action.delete && confirm("Delete this document from Clocked? Previously sent copies will remain with recipients.")) {
      run(async changed => {
        await request("/document?id=" + encodeURIComponent(action.delete), {method:"DELETE"});
        changed(); current.documents = current.documents.filter(d => d.id !== action.delete);
        files(); return "Document deleted.";
      });
    }
  };
  picker.onchange = () => {
    const file = picker.files[0];
    if (!file) return;
    if (!/\.(pdf|png|jpe?g)$/i.test(file.name)) return message("Choose a PDF, JPG or PNG file.", "err");
    if (!file.size || file.size > 5242880) return message("Choose a nonempty file up to 5 MB.", "err");
    if (queued.some(d => d.kind === kind && d.file.name === file.name && d.file.size === file.size && d.file.lastModified === file.lastModified)) {
      return message("This file is already ready to upload.", "err");
    }
    queued.push({ kind, file }); message(""); files();
  };
  form.onsubmit = event => {
    event.preventDefault();
    if (current && !queued.length) return wsCloseDialog("dlgDuty");
    run(async changed => {
      const uploading = queued.length;
      if (!current) message("Saving dates...", "pending");
      if (!current) {
        const range = { start:start.value, end:end.value };
        ranges = await mutate("POST", range);
        const saved = ranges.find(r => r.start === range.start && r.end === range.end);
        if (!saved) throw new Error("Could not find the saved period.");
        changed(); show(saved);
      }
      while (queued.length) {
        const { kind, file } = queued[0];
        message("Uploading " + file.name + "...", "pending");
        const query = new URLSearchParams({start:current.start,end:current.end,kind,name:file.name});
        const { id } = await request("/document?" + query, {method:"POST",body:file});
        changed(); current.documents.push({id, kind, filename:file.name}); queued.shift(); files();
      }
      return uploading ? "All files uploaded." : "Period saved.";
    });
  };
  return opener => {
    if (busy) { wsOpenDialog("dlgDuty", opener); return; }
    queued = []; ranges = []; workweek = ""; show(null);
    $("dlgDuty").querySelector(".ws-dialog").scrollTop = 0;
    $("dutySharing").textContent = (ws.mode === "personal" ? "" : "Managers can download files. ") + "All timesheet recipients receive them with matching reports, including scheduled emails.";
    wsOpenDialog("dlgDuty", opener);
    run(async () => {
      const data = await request("?editor=1");
      ranges = data.ranges; workweek = data.weekdays;
      show(ranges.find(r => r.start.slice(0,7) <= ws.period && r.end.slice(0,7) >= ws.period) || ranges[0]);
      return "";
    }).then(() => { if ($("dlgDuty").open) (current ? period : start).focus({preventScroll:true}); });
  };
})();
function wsOvertimeOn() { return wsOvertimeLabel([]) !== "Off"; }
/** What a manager should know about one person's recording, worst first. */
function wsMemberStatus(m) {
  const today = wsDataToday();
  const long = m.days.filter((day) => day.longSessionMinutes);
  if (long.length) return { text: "Check " + wsPlural(long.length, "day") + " with a session over 14h", tone: "warn" };
  // Whether someone records right now says nothing about an earlier month.
  if (ws.period !== wsCurrentPeriod()) return { text: m.stats.recordedDays ? "" : "No time recorded", tone: "" };
  if (m.tracking === "disabled") return { text: "Tracking off", tone: "off" };
  if (m.tracking === "no_device") return { text: m.lastRecorded ? "No device connected since " + wsModel.dayLabel(m.lastRecorded) : "No device connected", tone: "warn" };
  if (!m.lastRecorded) return { text: "Connected, nothing recorded yet", tone: "warn" };
  if (m.lastRecorded >= today) return { text: "Recorded today", tone: "ok" };
  const missed = wsModel.missedWeekdays(m.lastRecorded, today);
  return { text: (missed >= 2 ? "Nothing since " : "Last recorded ") + wsModel.dayLabel(m.lastRecorded), tone: missed >= 2 ? "warn" : "" };
}
function wsTeamFigures(current) {
  const members = ws.overview.members, sum = (pick) => members.reduce((total, m) => total + (pick(m) || 0), 0);
  const recorded = members.filter((m) => m.stats.recordedDays), days = sum((m) => m.stats.recordedDays);
  const total = sum((m) => m.stats.workedMinutes), month = wsModel.monthLabel(ws.period).split(" ")[0];
  if (!current) return "<div class='ws-figures'>" + wsFigure(month + " total", wsModel.duration(total), wsPlural(recorded.length, "person", "people") + " with time") +
    wsFigure("Average per person", wsModel.duration(recorded.length ? total / recorded.length : 0), "People with time this month") +
    wsFigure("Average day", wsModel.duration(days ? total / days : 0), wsPlural(days, "day") + " recorded in all") + "</div>";
  const today = members.filter((m) => m.lastRecorded && m.lastRecorded >= ws.overview.today).length;
  const flagged = members.filter((m) => wsMemberStatus(m).tone === "warn"), warn = flagged.length;
  const long = flagged.filter((m) => m.days.some((day) => day.longSessionMinutes)).length;
  const reason = !long ? "Not recording" : long === warn ? "Session over 14h" : "Not recording or over 14h";
  if (!warn) ws.attention = false;
  return "<div class='ws-figures'>" + wsFigure("Recorded today", today + "<span class='of'> of " + members.length + "</span>", wsEsc(wsModel.dayLabel(ws.overview.today))) +
    wsFigure("This week", wsModel.duration(sum((m) => m.weekMinutes)), "Since Monday") +
    wsFigure(month + " so far", wsModel.duration(total), wsPlural(recorded.length, "person", "people") + " with time") +
    wsFigure("Need a look", warn + (warn ? "<button type='button' class='text-button' data-action='attention' data-key='attention' aria-pressed='" + !!ws.attention + "'>" + (ws.attention ? "Show everyone" : "Show them") + "</button>" : ""), warn ? reason : "Everyone is recording", warn ? "warn" : "") + "</div>";
}
/** Setup steps for a team that is not running yet. */
function wsTeamSetup() {
  const members = ws.overview.members, d = ws.delivery;
  const steps = [
    [members.length > 1 || !!(ws.pending && ws.pending.length), "Invite your team", "Each person gets their own account and sees only their own hours.", "invite", "Invite people"],
    [members.some((m) => m.tracking === "tracking"), "Connect the first computer", "Install clocked on each work computer and sign in from its icon. Hours show up here on their own.", "settings-desktop", "Get the app"],
    [!!(d && d.set), "Choose who gets the timesheets", "Payroll or your accountant, by email, every month or week.", "settings-delivery", "Set recipients"]
  ];
  if (!d || steps.every((step) => step[0]) || members.some((m) => m.lastRecorded)) return "";
  return "<section class='ws-setup'><h2>Set up " + wsEsc(orgName) + "</h2><ol>" + steps.map(([done, title, text, action, label]) =>
    "<li class='" + (done ? "done" : "") + "'><div><strong>" + title + (done ? "<span class='sr-only'> (done)</span>" : "") + "</strong><p>" + text + "</p></div>" + (done ? "" : "<button type='button' data-action='" + action + "' data-key='setup-" + action + "'>" + label + "</button>") + "</li>").join("") + "</ol></section>";
}
function wsTeamSentText() {
  const report = wsReportMembers(), sent = report.filter((m) => ws.overview.sent && ws.overview.sent[m.id]);
  if (!sent.length) return "";
  const last = sent.map((m) => ws.overview.sent[m.id]).sort().at(-1);
  return "<b class='ok'>" + wsEsc(wsModel.monthLabel(ws.period).split(" ")[0]) + " was emailed " + wsEsc(wsStamp(last)) + "</b> for " + (sent.length === report.length ? "everyone with time." : sent.length + " of " + report.length + " people.");
}
function wsTeamHtml() {
  const current = ws.period === wsCurrentPeriod();
  const ready = !!ws.overview && wsReportMembers().length > 0;
  const head = "<div class='ws-title'><h1>Team<span class='count'>" + (ws.overview ? wsPlural(ws.overview.members.length, "person", "people") : "") + "</span></h1><div class='ws-title-actions'>" +
    "<button type='button'" + (ready || !ws.overview ? "" : " class='primary'") + " data-action='invite' data-key='invite'>Invite</button>" +
    (ready ? "<button type='button' class='primary' data-action='send-all' data-key='send-all'>Send timesheets</button>" : "") + "</div></div><div class='ws-toolbar'>" + wsMonthSelect() +
    (ws.overview && ws.overview.members.length > 5 ? "<input type='search' class='ws-search' data-role='search' placeholder='Find a person' aria-label='Find a person' value='" + wsEsc(ws.query) + "' />" : "") + "</div>";
  if (!ws.overview) return head + wsState("Loading team timesheets...", ws.overviewError, "reload");
  const stale = ws.overviewError ? "<p class='ws-feedback err' role='status'>" + wsEsc(ws.overviewError) + "</p>" : "";
  const archive = ws.overview.former?.length ? "<details class='ws-more'><summary>Former members</summary>" +
    ws.overview.former.map(m => "<p><a download='timesheet.csv' href='/api/team/preview?organizationId=" + encodeURIComponent(orgId) +
      "&amp;userId=" + encodeURIComponent(m.id) + "&amp;period=" + ws.period + "'>" + wsEsc(m.name || m.email) + " &middot; " + wsEsc(ws.period) + " CSV</a></p>").join("") + "</details>" : "";
  const setup = current ? wsTeamSetup() : "";
  const lines = [wsTeamSentText(), ready || !current ? wsDeliveryText() : ""].filter(Boolean);
  return head + stale + setup + (setup ? "" : wsTeamFigures(current)) +
    (setup || !lines.length ? "" : "<div class='ws-line'><p>" + lines.join(" ") + "</p><button type='button' class='text-button' data-action='settings-delivery' data-key='delivery'>Change delivery</button></div>") +
    "<div id='wsRosterPagerTop'></div><div id='wsRosterBody' class='ws-person-ledgers' aria-label='Team timesheets'></div><div id='wsRosterPager'></div><div id='wsRosterFoot' class='ws-ledger-team-total'></div>" +
    "<section id='wsUntracked' class='ws-untracked' aria-label='People without time this month'></section>" + archive + "<div class='ws-bottom' id='wsBottom'></div>";
}
function wsVisibleMembers() {
  const q = ws.query.trim().toLowerCase();
  return wsMembers().filter((m) => (!ws.attention || wsMemberStatus(m).tone === "warn") && (!q || (m.name + " " + m.email).toLowerCase().includes(q)));
}
/** A ready-to-send message for someone whose computer is not connected yet. */
function wsSetupLink(m, className) {
  const setup = "mailto:" + encodeURIComponent(m.email || "") + "?subject=" + encodeURIComponent("Set up clocked") + "&body=" + encodeURIComponent("1. Install clocked: " + location.origin + "/download\n2. Open it, click its icon near the clock and choose Sign in.\n3. Sign in as " + (m.email || "yourself") + ". Your hours are then recorded on their own.");
  return m.tracking === "no_device" ? "<a class='" + className + "' href='" + wsEsc(setup) + "'>Email setup steps</a>" : "";
}
function wsRosterPage(rows, page, size) {
  const index = Math.max(0, Math.min(page || 0, Math.ceil(rows.length / size) - 1));
  return { index, rows: rows.slice(index * size, (index + 1) * size), start: index * size + 1, end: Math.min((index + 1) * size, rows.length), total: rows.length };
}
const wsRosterSizes = { tracked: 25, untracked: 10 };
function wsRosterPager(page, group) {
  if (page.total <= wsRosterSizes[group]) return "";
  return "<nav class='ws-roster-pager' aria-label='" + (group === "tracked" ? "People with time" : "People without time") + " pages'><span role='status'>Showing " + page.start + "-" + page.end + " of " + page.total + "</span><div><button type='button' data-action='roster-page' data-group='" + group + "' data-index='" + (page.index - 1) + "'" + (page.index === 0 ? " disabled" : "") + ">Previous</button><button type='button' data-action='roster-page' data-group='" + group + "' data-index='" + (page.index + 1) + "'" + (page.end === page.total ? " disabled" : "") + ">Next</button></div></nav>";
}
function wsRenderRoster() {
  const body = $("wsRosterBody"); if (!body) return;
  const matching = wsVisibleMembers();
  // Anyone with hours this month is listed with them, so the rows always add up to the total.
  const current = ws.period === wsCurrentPeriod();
  const hasTime = (m) => (current && (!m.tracking || m.tracking === "tracking")) || m.stats.recordedDays > 0 || !!m.tzav8?.length;
  const tracked = matching.filter(hasTime), untracked = matching.filter((m) => !hasTime(m));
  const trackedPage = wsRosterPage(tracked, ws.rosterPage, wsRosterSizes.tracked);
  const otherPage = wsRosterPage(untracked, ws.untrackedPage, wsRosterSizes.untracked);
  ws.rosterPage = trackedPage.index; ws.untrackedPage = otherPage.index;
  const overtime = wsOvertimeOn();
  $("wsRosterPager").innerHTML = $("wsRosterPagerTop").innerHTML = wsRosterPager(trackedPage, "tracked");
  $("wsUntracked").hidden = !untracked.length;
  // A search or filter that only finds people without time shows them first, with no empty message above.
  const onlyUntracked = !tracked.length && untracked.length > 0 && !!(ws.query.trim() || ws.attention);
  $("wsUntracked").innerHTML = untracked.length ? "<div class='ws-roster-section-head'><h2 class='ws-roster-heading'>" + (current ? "Not recording" : "No time this month") + " <span>" + untracked.length + "</span></h2>" + wsRosterPager(otherPage, "untracked") + "</div><div class='ws-untracked-list'>" + otherPage.rows.map((m) => {
    return "<div class='ws-untracked-person'><span class='ws-person-initials' aria-hidden='true'>" + wsEsc(wsModel.initials(m.name)) + "</span><span class='ws-person-name'>" + wsEsc(m.name) + "<small>" + wsEsc(wsMemberStatus(m).text + (wsRoleTag(m.role) ? " / " + wsRoleTag(m.role) : "")) + "</small></span><span class='ws-row-actions'>" +
      wsSetupLink(m, "text-button") +
      "<button type='button' class='text-button' data-action='add-day' data-user='" + wsEsc(m.id) + "' data-key='add-day:" + wsEsc(m.id) + "'>Add time</button><button type='button' class='text-button' data-action='member-settings' data-id='" + wsEsc(m.id) + "' data-key='settings:" + wsEsc(m.id) + "'>Settings</button></span></div>";
  }).join("") + "</div>" + wsRosterPager(otherPage, "untracked") : "";
  body.innerHTML = trackedPage.rows.length ? trackedPage.rows.map((m) => {
    const open = ws.expanded.has(m.id), tag = wsRoleTag(m.role), status = wsMemberStatus(m);
    const byDate = new Map(m.days.map((day) => [day.date, day]));
    const pulse = Array.from({ length: wsModel.daysInMonth(ws.period) }, (_, index) => {
      const day = byDate.get(ws.period + "-" + wsModel.pad(index + 1));
      return "<i style='background:" + (day ? wsModel.WORK_SHADES[wsModel.workedLevel(day.minutes)] : "var(--border)") + "'></i>";
    }).join("");
    const flags = m.days.reduce((sum, day) => sum + (day.longBreakCount || 0), 0);
    const facts = [wsPlural(m.stats.recordedDays, "day"), m.tzav8?.length ? "Tzav 8 days: " + m.tzav8.length : "", tag, flags ? wsPlural(flags, "long break") + " flagged" : ""].filter(Boolean).join(" / ");
    return "<article data-tracking='" + wsEsc(m.tracking || "") + "' class='ws-person-ledger" + (open ? " open" : "") + "'><button type='button' class='ws-person-toggle' data-action='toggle-member' data-id='" + wsEsc(m.id) + "' data-key='member:" + wsEsc(m.id) + "' aria-expanded='" + open + "' aria-controls='detail-" + wsEsc(m.id) + "'><span class='ws-person-initials' aria-hidden='true'>" + wsEsc(wsModel.initials(m.name)) + "</span><span class='ws-person-name'>" + wsEsc(m.name) + "<small>" + wsEsc(facts) + "</small></span><span class='ws-person-status " + status.tone + "'>" + wsEsc(status.text) + "</span><span class='ws-person-pulse' aria-hidden='true'>" + pulse + "</span><span class='ws-person-time mono'>" + wsModel.duration(m.stats.workedMinutes) + "</span>" +
      (overtime ? "<span class='ws-person-overtime mono'>" + wsOvertimeLabel(m.days) + "<small>overtime</small></span>" : "") + wsArrow + "</button>" +
      "<div id='detail-" + wsEsc(m.id) + "'" + (open ? "" : " hidden") + ">" + (open ? wsMemberDetail(m, false) : "") + "</div></article>";
  }).join("") : onlyUntracked ? "" : "<p class='ws-empty'>" + (wsMembers().length ? (matching.length ? "Nobody has recorded time this month." : "Nobody matches your search.") : "No members yet. Invite someone to get started.") + "</p>";
  const total = matching.reduce((sum, m) => sum + m.stats.workedMinutes, 0);
  $("wsRosterFoot").innerHTML = tracked.length > 1 && total ? "<span>" + (ws.query.trim() || ws.attention ? "People shown" : "Total") + "</span><span class='ws-total-hours'><strong class='mono'>" + wsModel.duration(total) + "</strong>" + (overtime ? "<span class='mono'>" + wsOvertimeLabel(matching.flatMap((m) => m.days)) + "<small>overtime</small></span>" : "") + "</span>" : "";
  wsRenderBottom();
}
function wsRenderBottom() {
  const bottom = $("wsBottom");
  if (!bottom) return;
  const count = ws.pending ? ws.pending.length : 0;
  bottom.innerHTML = count ? "<button type='button' class='text-button' data-action='invite' data-key='pending'>" + wsPlural(count, "pending invitation") + "</button>" : "";
}
function wsLedgerHtml(days, userId, sessions, duty = [], blanks = []) {
  const known = new Set(days.map((d) => d.date));
  const today = wsDataToday();
  const row = (date, extra) => ({ date, minutes: 0, breakMinutes: 0, ...extra });
  const missing = duty.filter((date) => !known.has(date)).map((date) => row(date, { dutyOnly: true }));
  const empty = blanks.filter((date) => !known.has(date) && !duty.includes(date)).map((date) => row(date, { blank: true }));
  const recorded = days;
  days = days.concat(missing, empty);
  if (!days.length) return "<p class='ws-empty'>No time recorded in this period.</p>";
  const axis = wsModel.axis(recorded), span = axis.to - axis.from;
  const place = (from, to) => "<i class='ws-session-mark' style='left:" + Math.max(0, (from - axis.from) / span * 100) + "%;width:" + Math.max(.6, (to - from) / span * 100) + "%'></i>";
  const weeks = wsModel.weekGroups(days).reverse();
  if (!ws.weekStates) ws.weekStates = new Map();
  const weekdays = new Intl.DateTimeFormat("en", { weekday: "short", timeZone: "UTC" });
  const dates = new Intl.DateTimeFormat("en", { month: "short", day: "numeric", timeZone: "UTC" });
  const short = (date) => dates.format(new Date(date + "T00:00:00Z"));
  return "<div class='ws-ledger" + (duty.length ? " has-duty" : "") + "'>" + weeks.map((week, index) => {
    const dutyCount = week.days.filter(d => duty.includes(d.date)).length;
    const weekKey = ws.period + ":" + userId + ":" + week.start;
    const open = ws.weekStates.has(weekKey) ? ws.weekStates.get(weekKey) : !userId || index === 0 || week.days.some((d) => d.longSessionMinutes);
    const count = week.days.filter(d => !d.dutyOnly && !d.blank).length;
    const first = week.days[0].date, last = week.days.at(-1).date;
    const name = today >= week.start && today < wsModel.addDays(week.start, 7) ? "This week" : "";
    return "<details class='ws-week' data-week='" + wsEsc(weekKey) + "'" + (open ? " open" : "") + "><summary><span>" + (name ? name + "<small>" + short(first) + (first === last ? "" : " - " + short(last)) + "</small>" : short(first) + (first === last ? "" : " - " + short(last))) + "<small>" + wsPlural(count, "day") + (dutyCount ? " / Tzav 8 days: " + dutyCount : "") + "</small></span><span class='mono'>" + wsModel.duration(week.minutes) + "<span class='ws-week-chevron' aria-hidden='true'>" + wsChevron(false) + "</span></span></summary><div class='ws-week-days'>" + [...week.days].reverse().map((day) => {
      const stamp = "<span class='ws-date-stamp'><b>" + weekdays.format(new Date(day.date + "T00:00:00Z")) + "</b> " + short(day.date) + "</span>" + (duty.includes(day.date) ? "<span class='ws-duty-tag'>Tzav 8</span>" : "");
      const open = "<button type='button' class='ws-ledger-day" + (day.blank ? " blank" : "") + "' data-action='open-day' data-user='" + wsEsc(userId) + "' data-date='" + day.date + "' data-key='day:" + wsEsc(userId) + ":" + day.date + "'";
      if (day.dutyOnly) return open + ">" + stamp + "<span class='ws-blank'>No time recorded</span></button>";
      if (day.blank) return open + ">" + stamp + "<span class='ws-blank'>" + (day.date === today ? "Nothing recorded yet today" : "No time recorded<small>Listed as Vacation in the timesheet</small>") + "</span></button>";
      const own = sessions ? sessions.filter((session) => session.date === day.date) : [];
      const from = wsModel.minutesOf(day.start), to = wsModel.minutesOf(day.end);
      const marks = own.length ? own.map((session) => place(session.startMin, session.endMin)).join("") : place(from, to <= from ? 1440 : to);
      const badge = duty.includes(day.date) ? "Tzav 8, " : "";
      const extra = [day.longSessionMinutes ? "Check: " + wsModel.duration(day.longSessionMinutes) + " session" : "", day.breakMinutes ? wsModel.shortDuration(day.breakMinutes) + " break" : "", wsTimeAccounting([day])].filter(Boolean).join(" / ");
      const text = badge + wsModel.dayLabel(day.date, true) + ", " + wsModel.duration(day.minutes) + " worked, " + day.start + " to " + day.end + (extra ? ", " + extra : "");
      return open + " aria-label='" + wsEsc(text) + "'>" + stamp + "<span class='ws-day-span mono'>" + day.start + " - " + day.end + "</span><span class='ws-session-track' aria-hidden='true'>" + marks + "</span><span class='ws-day-breaks" + (day.longSessionMinutes ? " warn" : "") + "'>" + wsEsc(extra) + "</span><span class='ws-day-amount mono'>" + wsModel.duration(day.minutes) + "</span></button>";
    }).join("") + "</div></details>";
  }).join("") + "</div>";
}
function wsTimeAccounting(days) {
  const sum = (pick) => days.reduce((total, day) => total + (day[pick] || 0), 0);
  const flags = sum("longBreakCount");
  return [
    sum("paidLunchMinutes") ? wsModel.shortDuration(sum("paidLunchMinutes")) + " paid lunch" : "",
    sum("overtimeMinutes") ? wsModel.shortDuration(sum("overtimeMinutes")) + " overtime" : "",
    flags ? flags + " long break" + (flags === 1 ? "" : "s") + " flagged" : ""
  ].filter(Boolean).join(" / ");
}
function wsOvertimeLabel(days) {
  const report = ws.page === "stats" ? ws.annual : ws.overview;
  const enabled = report && ["daily", "weekly"].includes(report.overtimeMode);
  return enabled ? wsModel.duration(days.reduce((sum, day) => sum + (day.overtimeMinutes || 0), 0)) : "Off";
}
function wsMemberDetail(m, inSheet) {
  const stats = ws.page === "stats";
  const days = stats ? wsWindowDays(m.days) : m.days;
  const accounting = wsTimeAccounting(days);
  const sent = !stats && ws.overview.sent && ws.overview.sent[m.id];
  const facts = [sent ? "Emailed " + wsStamp(sent) + "." : "", accounting ? accounting + "." : ""].filter(Boolean).join(" ");
  const actions = stats ? "" : "<div class='ws-detail-actions'><button type='button' data-action='add-day' data-user='" + wsEsc(m.id) + "' data-key='add-day:" + wsEsc(m.id) + "'>Add time</button>" +
    (days.length || m.tzav8?.length ? "<button type='button' data-action='preview' data-user='" + wsEsc(m.id) + "' data-key='preview:" + wsEsc(m.id) + "'>Preview CSV</button>" : "") +
    "<button type='button' data-action='member-settings' data-id='" + wsEsc(m.id) + "' data-key='settings:" + wsEsc(m.id) + "'>Hours and settings</button>" + wsSetupLink(m, "btn") + "</div>";
  return "<section class='ws-member-ledger' aria-label='" + wsEsc(m.name) + ", days'>" + actions + (facts ? "<p class='ws-note'>" + wsEsc(facts) + "</p>" : "") +
    (stats ? "" : wsDutyFiles(m.documents)) + wsLedgerHtml(days, m.id, null, stats ? [] : m.tzav8, stats ? [] : m.vacation) +
    (stats ? "" : wsProjectSummary({projects:m.projects,totalMinutes:days.reduce((n,d) => n+d.minutes,0),
      paidLunchMinutes:days.reduce((n,d) => n+(d.paidLunchMinutes || 0),0)})) + "</section>";
}

// Personal and worker timesheet
function wsPersonalTrackingHtml() {
  const status = ws.me.tracking && ws.me.tracking.status;
  if (status === "no_device") return "<section class='ws-setup'><h2>No device connected</h2><p>Your hours are recorded by the clocked app on your computer. Set it up once and they show up here on their own.</p><ol>" +
    "<li><div><strong>Install clocked</strong><p>For Windows, macOS or Linux.</p></div><a class='btn primary' href='/download'>Download</a></li>" +
    "<li><div><strong>Sign in from the app</strong><p>Click the clocked icon near your computer's clock and choose Sign in. Use " + wsEsc(ws.me.user.email) + ".</p></div></li>" +
    "<li><div><strong>Come back here</strong><p>Lock your screen or take a break. The time you worked appears after the next sync.</p></div><button type='button' data-action='check-device' data-key='check-device'>Check again</button></li></ol>" +
    "<p class='ws-note'>Creating a device token alone does not connect the app. <button type='button' class='text-button' data-action='settings-desktop' data-key='settings-desktop'>Connect a device by hand</button></p></section>";
  if (ws.period !== wsCurrentPeriod()) return "<p class='ws-empty'>No time was recorded in " + wsEsc(wsModel.monthLabel(ws.period)) + ".</p>";
  const message = status === "disabled"
    ? "Cloud sync is paused. The desktop app may still record locally; queued records upload when sync resumes."
    : status === "tracking"
      ? "Device connected and cloud sync enabled, but nothing has synced for this month. If you worked, check that clocked is running on your computer."
      : "Nothing has synced for this month. Check that clocked is running on your computer.";
  return "<div class='ws-notice' role='status'><p>" + message + "</p><button type='button' class='text-button' data-action='settings-desktop' data-key='settings-desktop'>App and devices</button></div>";
}
/** Workers without edit access need a person to turn to, with the day already named. */
function wsAskManager(subject) {
  const manager = ws.mode === "worker" && ws.me.managers && ws.me.managers[0];
  return manager ? " <a href='" + wsEsc("mailto:" + encodeURIComponent(manager.email) + "?subject=" + encodeURIComponent("My clocked timesheet, " + subject)) + "'>Email " + wsEsc(manager.name) + "</a>" : "";
}
function wsLongHtml(days) {
  const long = days.filter((day) => day.longSessionMinutes);
  return long.length ? "<div class='ws-notice' role='status'><p>" + wsEsc(wsLongFact(long)) + ". A session of 14 hours or more often means recording was left on.</p><button type='button' class='text-button' data-action='open-day' data-user='' data-date='" + long[0].date + "' data-key='long-day'>Review</button></div>" : "";
}
/** A recording that quietly stopped is the worst surprise at the end of a month. */
function wsStaleHtml(days) {
  if (ws.period !== wsCurrentPeriod() || !days.length) return "";
  const status = ws.me.tracking && ws.me.tracking.status, last = days.at(-1).date;
  const missed = wsModel.missedWeekdays(last, wsDataToday());
  if (status !== "no_device" && missed < 2) return "";
  return "<div class='ws-notice' role='status'><p>" + (status === "no_device" ? "No computer is connected, so new time is not being recorded." : status === "disabled" ? "Cloud sync is paused, so new time is not showing up here."
    : "Nothing recorded since " + wsEsc(wsModel.dayLabel(last)) + ". If you have been working, check that clocked is running and signed in on your computer.") + (missed ? " Until then, weekdays without time are listed as Vacation in the timesheet." : "") +
    "</p><button type='button' class='text-button' data-action='settings-desktop' data-key='settings-desktop'>App and devices</button></div>";
}
const dutyButton = "<button type='button' data-action='duty' data-key='duty' title='Tzav 8 is emergency reserve duty in Israel'>My Tzav 8</button>";
function wsPersonalFigures(data, days) {
  const month = wsModel.monthLabel(ws.period).split(" ")[0], breaks = days.reduce((sum, d) => sum + d.breakMinutes, 0);
  const count = wsPlural(days.length, "day") + " with time" + (data.tzav8?.length ? " / Tzav 8 days: " + data.tzav8.length : "");
  if (ws.period !== wsCurrentPeriod()) return "<div class='ws-figures'>" + wsFigure(month + " total", wsModel.duration(data.totalMinutes), count) +
    wsFigure("Average day", wsModel.duration(days.length ? data.totalMinutes / days.length : 0), "On days with time") +
    wsFigure("Breaks", wsModel.duration(breaks), "Not counted as worked") + "</div>";
  const today = days.find((d) => d.date === wsDataToday());
  return "<div class='ws-figures'>" + wsFigure("Today", wsModel.duration(today ? today.minutes : 0), today ? wsEsc(today.start + " - " + today.end) : "Nothing recorded yet") +
    wsFigure("This week", wsModel.duration(data.weekMinutes), "Since Monday") +
    wsFigure(month + " so far", wsModel.duration(data.totalMinutes), count) + "</div>";
}
function wsProjectSummary(data) {
  return (data.projects || []).length ? "<section class='ws-projects'><h2>By project</h2>" + (function () {
    const max = data.projects.reduce((a, p) => Math.max(a, p.minutes || 0), 0) || 1;
    return data.projects.map((p) => "<div class='ws-project'><span title='" + wsEsc(p.name) + "'>" + wsEsc(p.name) + "</span><i style='background:" + p.color + ";width:" + Math.max(0, Math.round((p.minutes / max) * 100)) + "%'></i><span class='mono' style='text-align:right'>" + wsModel.duration(p.minutes) + "</span></div>").join("");
  })() + "<p class='ws-note'>Recorded worked time " + wsModel.duration(data.totalMinutes - (data.paidLunchMinutes || 0)) + (data.paidLunchMinutes ? " &middot; Paid lunch " + wsModel.duration(data.paidLunchMinutes) : "") + "</p></section>" : "";
}
function wsPersonalHtml() {
  const worker = ws.mode === "worker", data = ws.personal;
  const days = data ? data.recordedDays || [] : [];
  const head = "<div class='ws-title'><h1>My timesheet</h1><div class='ws-title-actions'>" +
    (data && wsCanAdd() ? "<button type='button' data-action='add-day' data-user='' data-key='add-day:'>Add time</button>" : "") +
    (worker ? (days.length ? "<button type='button' data-action='preview' data-user='' data-key='preview:'>View CSV</button>" : "") : "<button type='button'" + (days.length ? " class='primary'" : "") + " data-action='personal-send' data-key='personal-send'>Send timesheet</button>") + "</div></div>";
  const toolbar = "<div class='ws-toolbar'>" + wsMonthSelect() + (ws.me.tzav8Enabled ? dutyButton : "") + "</div>";
  if (!data) return head + toolbar + wsState("Loading your timesheet...", ws.personalError, "reload");
  const ask = wsAskManager(wsModel.monthLabel(ws.period));
  const permission = worker ? wsCanEdit()
    ? "You can add missing time and edit existing sessions. Select a day to start."
    : wsCanAdd() ? "You can add missing time. Ask your team manager to change existing sessions." + ask
      : "Your team manager handles corrections to your timesheet." + ask : "";
  const sent = data.sent ? "<b class='ok'>" + wsEsc(wsModel.monthLabel(ws.period).split(" ")[0]) + " was emailed " + wsEsc(wsStamp(data.sent)) + ".</b>" : "";
  const delivery = days.length ? wsDeliveryText() : "";
  const lines = [sent, delivery, permission].filter(Boolean).join(" ");
  const empty = !days.length && !data.tzav8?.length;
  const projects = wsProjectSummary(data);
  return head + toolbar + (empty ? wsPersonalTrackingHtml() : wsStaleHtml(days) + wsLongHtml(days) + wsPersonalFigures(data, days)) +
    (lines ? "<div class='ws-line'><p>" + lines + "</p>" + (delivery && !worker ? "<button type='button' class='text-button' data-action='settings-delivery' data-key='delivery'>Change delivery</button>" : "") + "</div>" : "") +
    (empty ? "" : wsLedgerHtml(days, "", data.sessions || [], data.tzav8, data.vacation) + "<details class='ws-more'><summary>How breaks are counted</summary><p>" + BREAK_NOTE + "</p></details>") + projects;
}

// Stats
const wsLocalDate = () => { const t = wsToday(); return wsModel.period(t.y, t.m) + "-" + wsModel.pad(t.d); };
/** Turn the chosen range into dates. Nothing after today is ever shown. */
function wsRangeDates() {
  const range = ws.range || { preset: "30" }, today = wsLocalDate();
  if (range.preset === "custom") return { start: range.start, end: range.end > today ? today : range.end };
  if (range.preset === "month") return { start: today.slice(0, 7) + "-01", end: today };
  if (range.preset === "last-month") { const month = wsModel.shiftPeriod(today.slice(0, 7), -1); return { start: month + "-01", end: month + "-" + wsModel.daysInMonth(month) }; }
  if (range.preset.length === 4) return { start: range.preset + "-01-01", end: range.preset + "-12-31" > today ? today : range.preset + "-12-31" };
  return { start: wsModel.addDays(today, 1 - Number(range.preset)), end: today };
}
function wsReadRange(value) {
  const [start, end] = String(value || "").split("_");
  const real = (date) => /^\d{4}-\d{2}-\d{2}$/.test(date) && !isNaN(Date.parse(date)) && new Date(date).toISOString().slice(0, 10) === date;
  if (/^20\d\d$/.test(value) && Number(value) <= wsToday().y) return { preset: value };
  if (end && real(start) && real(end) && start <= end && start <= wsLocalDate() && start >= "2000-01-01") return { preset: "custom", start, end };
  return { preset: ["90", "month", "last-month"].includes(value) ? value : "30" };
}
function wsSetRange(range) { ws.range = range; wsSyncUrl(true); wsLoadYear(); wsRender(); }
function wsSetWindow(a, b) { wsSetRange({ preset: "custom", start: a < b ? a : b, end: a < b ? b : a }); }
function wsWindowDays(days) { const range = wsRangeDates(); return days.filter((day) => day.date >= range.start && day.date <= range.end); }
function wsStatsMembers() { return ws.annual.members.map((member) => { const days = wsWindowDays(member.days); return { ...member, days, stats: wsModel.statsForDays(days) }; }); }
function wsWindowLabel() {
  const range = wsRangeDates();
  const label = (date) => new Intl.DateTimeFormat("en", { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" }).format(new Date(date + "T00:00:00Z"));
  return label(range.start) + " to " + label(range.end);
}
new ResizeObserver(() => {
  const chart = $("wsMain").querySelector(".ws-chart-scroll");
  // Keep the newest days in view when the page gets narrower.
  if (chart && chart.dataset.width !== String(chart.clientWidth)) { chart.dataset.width = chart.clientWidth; chart.scrollLeft = chart.scrollWidth; }
}).observe($("wsMain"));
function wsMetrics(stats, all) {
  const days = stats.recordedDays, people = all ? wsStatsMembers().filter((m) => m.stats.recordedDays).length : 0;
  return "<div class='ws-figures'>" +
    wsFigure("Worked", wsModel.duration(stats.workedMinutes), all ? wsPlural(people, "person", "people") + " with time" : wsPlural(days, "day") + " with time") +
    wsFigure("Average day", wsModel.duration(days ? stats.workedMinutes / days : 0), all ? "Per person, on days with time" : "On days with time") +
    wsFigure("Breaks per day", wsModel.shortDuration(stats.avgBreakMinutes), wsModel.rate(stats.breaksPerDay) + " breaks on average") + "</div>";
}
function wsStatsHtml() {
  const team = wsIsTeam(), range = ws.range || { preset: "30" }, dates = wsRangeDates(), year = wsToday().y;
  const option = (value, label, on) => "<option value='" + wsEsc(value) + "'" + (on ? " selected" : "") + ">" + wsEsc(label) + "</option>";
  const years = Array.from({ length: 5 }, (_, i) => String(year - i));
  if (range.preset.length === 4 && !years.includes(range.preset)) years.push(range.preset);
  let filters = "<label>Dates<select data-role='range'>" + option("month", "This month", range.preset === "month") + option("last-month", "Last month", range.preset === "last-month") + option("30", "Last 30 days", range.preset === "30") + option("90", "Last 90 days", range.preset === "90") +
    years.map((y) => option(y, y === String(year) ? "This year" : y, range.preset === y)).join("") + option("custom", "Custom dates", range.preset === "custom") + "</select></label>";
  if (range.preset === "custom") filters += "<label>From<input id='wsZoomStart' type='date' value='" + dates.start + "' max='" + wsLocalDate() + "' required></label><label>To<input id='wsZoomEnd' type='date' value='" + dates.end + "' max='" + wsLocalDate() + "' required></label><button type='button' data-action='zoom-apply'>Show</button>";
  if (team && ws.annual) {
    if (ws.scope !== "all" && !wsMember(ws.scope)) ws.scope = "all";
    filters += "<label>Person<select data-role='scope'>" + option("all", "Everyone", ws.scope === "all") + wsMembers().map((m) => option(m.id, m.name, ws.scope === m.id)).join("") + "</select></label>";
  }
  const head = "<div class='ws-title'><h1>" + (team ? "Team stats" : "My stats") + "</h1></div><div class='ws-stats-filters'>" + filters + "</div>";
  if (!ws.annual) return head + wsState("Loading " + wsWindowLabel() + "...", ws.annualError, "reload-year");
  const all = team && ws.scope === "all";
  const member = team && !all ? wsMember(ws.scope) : null;
  const days = wsWindowDays(all ? ws.annual.members.flatMap((m) => m.days) : member ? member.days : ws.annual.days);
  if (!team && !days.length && ws.me.tracking && ws.me.tracking.status === "no_device") return head + "<div class='ws-notice'><p>No computer is connected yet, so there are no hours to show. Install clocked and sign in once, and this page fills itself.</p><button type='button' class='text-button' data-action='settings-desktop'>App and devices</button></div>";
  const span = (Date.parse(dates.end) - Date.parse(dates.start)) / 86400000 + 1;
  return head + (member && member.tracking && member.tracking !== "tracking" ? "<p class='ws-notice'>" + wsEsc(member.name) + " is not tracking now: " + (member.tracking === "disabled" ? "tracking off" : "no device connected") + ".</p>" : "") +
    wsMetrics(wsModel.statsForDays(days), all) + (span <= 92 ? wsRangeChartHtml(days, all ? null : member ? member.id : "") : wsWorkedCalendarHtml(days, all ? null : member ? member.id : "")) +
    (all ? wsComparisonHtml() : "") + "<details class='ws-more'><summary>How these numbers are worked out</summary><p>" + BREAK_NOTE + " Averages cover days with recorded time, including days without breaks, and leave out days with none.</p>" + (team ? wsPolicyNote() : "") + "</details>";
}
function wsComparisonHtml() {
  const allMembers = wsStatsMembers();
  const withoutRecords = allMembers.filter((member) => member.tracking && member.tracking !== "tracking" && member.stats.recordedDays === 0);
  const rows = wsModel.sortMembers(allMembers.filter((member) => !withoutRecords.includes(member)), ws.sort);
  const max = rows.reduce((a, m) => Math.max(a, m.stats.workedMinutes), 0);
  const option = (value, label) => "<option value='" + value + "'" + (ws.sort === value ? " selected" : "") + ">" + label + "</option>";
  return "<section class='ws-section'><div class='ws-section-head'><h2>By person</h2>" +
    "<label>Sort by<select data-role='sort'>" + option("worked", "Most hours") + option("average", "Longest breaks") + option("breaks", "Most breaks") + option("name", "Name") + "</select></label></div>" +
    "<table class='ws-compare'><caption class='sr-only'>Hours and breaks by person</caption><thead><tr><th scope='col'>Person</th><th scope='col' class='num'>Worked</th><th scope='col' class='num wide-only'>Days</th><th scope='col' class='num'>Average day</th><th scope='col' class='num'>Breaks per day</th></tr></thead><tbody>" +
    rows.map((m) => {
      const recorded = m.stats.recordedDays > 0;
      return "<tr><td><button type='button' class='text-button' data-action='open-sheet' data-id='" + wsEsc(m.id) + "' data-key='sheet:" + wsEsc(m.id) + "' aria-label='Review " + wsEsc(m.name) + ", days'>" + wsEsc(m.name) + "</button>" + (m.tracking && m.tracking !== "tracking" ? "<small>Not tracking now: " + (m.tracking === "disabled" ? "tracking off" : "no device connected") + "</small>" : recorded ? "" : "<small>No recorded days</small>") + "</td>" +
        "<td class='num ws-bar'>" + wsModel.duration(m.stats.workedMinutes) + "<i style='width:" + (max ? m.stats.workedMinutes / max * 100 : 0) + "%'></i></td><td class='num wide-only'>" + m.stats.recordedDays + "</td>" +
        "<td class='num'>" + (recorded ? wsModel.duration(m.stats.workedMinutes / m.stats.recordedDays) : "-") + "</td>" +
        "<td class='num'>" + (recorded ? wsModel.shortDuration(m.stats.avgBreakMinutes) : "-") + "</td></tr>";
    }).join("") + "</tbody></table>" +
    (withoutRecords.length ? "<details class='ws-more'><summary>Not tracking now: " + withoutRecords.length + " member" + (withoutRecords.length === 1 ? "" : "s") + " with no recorded time in this view</summary><ul>" + withoutRecords.map((member) => "<li>" + wsEsc(member.name) + " <small>" + (member.tracking === "disabled" ? "Tracking off" : "No device connected") + "</small></li>").join("") + "</ul></details>" : "") + "</section>";
}
function wsPolicyNote() {
  if (ws.policy === undefined) return "";
  return "<p>" + (ws.policy
    ? "Team inactivity limit: " + Math.round(ws.policy.timeout_secs / 60) + " minutes without input. Desktop apps apply it after their next sync, so gaps from before a change may reflect each computer's own setting."
    : "Each computer uses its own inactivity limit, so the same pause can end a session on one computer and not on another. Set a team limit in Settings to make them comparable.") + "</p>";
}
function wsWorkedCalendarHtml(days, userId) {
  const range = wsRangeDates();
  const cal = wsModel.yearCalendar(Number(range.start.slice(0, 4)), range.start, range.end);
  const byDate = new Map();
  for (const day of days) byDate.set(day.date, (byDate.get(day.date) || 0) + day.minutes);
  const people = userId === null ? Math.max(1, wsStatsMembers().filter((m) => m.stats.recordedDays).length) : 1;
  const labels = ["Mon", "", "Wed", "", "Fri", "", ""];
  const months = cal.months.map((month) => "<span style='grid-column:" + (month.week + 2) + "'>" + month.label + "</span>").join("");
  let cells = "";
  for (let row = 0; row < 7; row++) {
    cells += "<span class='ws-cal-day' aria-hidden='true'>" + labels[row] + "</span>";
    for (let week = 0; week < cal.weeks; week++) {
      const date = cal.dates[week * 7 + row];
      if (!date) { cells += "<span class='ws-cal-cell outside'></span>"; continue; }
      const recorded = byDate.has(date), minutes = byDate.get(date) || 0;
      const text = wsModel.dayLabel(date, true) + ", " + date.slice(0, 4) + ": " + (recorded ? wsModel.duration(minutes) + " worked" : "no recorded time");
      cells += "<button type='button' class='ws-cal-cell" + (recorded ? "" : " none") + "'" + (recorded ? " style='--shade:" + wsModel.WORK_SHADES[wsModel.workedLevel(minutes / people)] + "'" : "") + " tabindex='-1' aria-label='" + wsEsc(text) + "' title='" + wsEsc(text) + "' data-action='" + (userId === null ? "year-team-day" : "open-day") + "' data-user='" + wsEsc(userId || "") + "' data-date='" + date + "' data-key='cal:" + wsEsc(userId || "all") + ":" + date + "'></button>";
    }
  }
  return "<section class='ws-contributions'><div class='ws-section-head'><h2>Day by day</h2><small>" + wsEsc(wsWindowLabel()) + "</small></div>" +
    "<div class='ws-chart-scroll' data-window='" + range.start + range.end + "'><div class='ws-cal-months' aria-hidden='true' style='--weeks:" + cal.weeks + "'><span></span>" + months + "</div><div class='ws-cal' tabindex='0' style='--weeks:" + cal.weeks + "' role='group' aria-label='Worked time each day. Use the arrow keys to move between days.'>" + cells + "</div></div>" +
    "<div class='ws-chart-footer'><span>Select a day for its sessions, or drag across days to zoom in.</span><div class='ws-legend'><span>Less</span><i class='none-key'></i>" + wsModel.WORK_SHADES.map((shade, i) => "<i style='background:" + shade + "' title='" + wsModel.WORK_LEVELS[i] + (userId === null ? " per person" : "") + "'></i>").join("") + "<span>More</span></div></div></section>";
}
function wsRangeChartHtml(days, userId) {
  const range = wsRangeDates(), byDate = new Map(), dates = [];
  for (const day of days) byDate.set(day.date, (byDate.get(day.date) || 0) + day.minutes);
  for (let date = range.start; date <= range.end; date = wsModel.addDays(date, 1)) dates.push(date);
  const top = Math.max(120, ...byDate.values()), step = [2, 4, 8, 12, 20, 40, 80, 160, 400].find((hours) => hours * 120 >= top) || Math.ceil(top / 120);
  const max = step * 120, stride = Math.max(1, Math.ceil(dates.length / 6));
  const short = (date) => new Intl.DateTimeFormat("en", { month: "short", day: "numeric", timeZone: "UTC" }).format(new Date(date + "T00:00:00Z"));
  const bars = dates.map((date, index) => {
    const minutes = byDate.get(date) || 0;
    const text = wsModel.dayLabel(date, true) + ": " + (byDate.has(date) ? wsModel.duration(minutes) + " worked" : "no recorded time");
    return "<button type='button' class='ws-range-point" + (byDate.has(date) ? " recorded" : "") + "' aria-label='" + wsEsc(text) + "' title='" + wsEsc(text) + "' data-action='" + (userId === null ? "year-team-day" : "open-day") + "' data-user='" + wsEsc(userId || "") + "' data-date='" + date + "' data-key='range:" + date + "'><i style='height:" + (minutes / max * 100) + "%'></i>" +
      (index % stride === 0 && dates.length - index > stride / 2 ? "<span class='ws-range-label'>" + short(date) + "</span>" : "") + "</button>";
  }).join("");
  return "<section class='ws-contributions'><div class='ws-section-head'><h2>Day by day</h2><small>" + wsEsc(wsWindowLabel()) + "</small></div><div class='ws-range-frame'><div class='ws-range-axis' aria-hidden='true'><span>" + max / 60 + "h</span><span>" + max / 120 + "h</span><span>0h</span></div><div class='ws-chart-scroll' data-window='" + range.start + range.end + "'><div class='ws-range-bars' role='group' aria-label='Worked time each day' style='min-width:" + dates.length * 9 + "px'><div class='ws-range-rule top'></div><div class='ws-range-rule middle'></div><div class='ws-range-rule bottom'></div>" + bars + "</div></div></div></section>";
}
function wsOpenYearTeamDay(date, opener) {
  ws.sheetId = "";
  ws.sheetDay = date;
  const members = wsMembers().filter((member) => member.days.some((day) => day.date === date));
  $("dlgSheetBody").innerHTML = wsDialogHead("dlgSheetTitle", wsModel.dayLabel(date, true)) + "<p class='sub'>Who recorded time on this day</p><div class='ws-recent-days'>" +
    (members.length ? members.map((member) => "<button type='button' data-action='open-day' data-user='" + wsEsc(member.id) + "' data-date='" + date + "'><span>" + wsEsc(member.name) + "</span><span class='mono'>" + wsModel.duration(member.days.find((day) => day.date === date).minutes) + "</span></button>").join("") : "<p class='ws-note'>No sessions recorded on this day.</p>") + "</div>";
  if (!$("dlgSheet").open) wsOpenDialog("dlgSheet", opener);
}

// ---- member sheet (Stats) ----
function wsOpenSheet(id, opener) {
  ws.sheetId = id;
  ws.sheetDay = "";
  wsRenderSheet();
  wsOpenDialog("dlgSheet", opener);
}
function wsRenderSheet() {
  const m = ws.page === "stats" ? wsStatsMembers().find((member) => member.id === ws.sheetId) : wsMember(ws.sheetId);
  const body = $("dlgSheetBody");
  const top = body.scrollTop;
  if (!m) { body.innerHTML = wsDialogHead("dlgSheetTitle", "Member") + "<p>This member is no longer on the team.</p>"; return; }
  body.innerHTML = wsDialogHead("dlgSheetTitle", m.name) +
    "<p class='sub'>" + wsEsc(wsWindowLabel()) + ", " + wsPlural(m.stats.recordedDays, "day") + " with time</p>" +
    "<div class='ws-sheet-summary'><div>Worked<strong>" + wsModel.duration(m.stats.workedMinutes) + "</strong></div><div>Average day<strong>" + wsModel.duration(m.stats.recordedDays ? m.stats.workedMinutes / m.stats.recordedDays : 0) + "</strong></div><div>Breaks per day<strong>" + wsModel.shortDuration(m.stats.avgBreakMinutes) + "</strong></div></div>" +
    wsMemberDetail(m, true);
  body.scrollTop = top;
}
function wsRefreshSheet() {
  if (!$("dlgSheet").open) return;
  if (ws.sheetDay) wsOpenYearTeamDay(ws.sheetDay); else wsRenderSheet();
}

// ---- day dialog ----
function wsMemberTarget(userId, period = ws.period) {
  const query = "organizationId=" + encodeURIComponent(orgId) + "&userId=" + encodeURIComponent(userId);
  return { key: orgId + ":" + userId + ":" + period, period, label: userId,
    hoursUrl: "/api/team/hours?" + query + "&period=" + period, editUrl: "/api/team/manual-session?" + query };
}
function wsOpenDay(userId, date, opener) {
  ws.day = { userId: userId || "", date };
  if (userId) {
    const target = wsMemberTarget(userId, date.slice(0, 7));
    if (ws.memberKey !== target.key || !ws.memberData) memberView.load(target);
  } else if (!ws.personal || ws.personal.period !== date.slice(0, 7)) {
    const period = date.slice(0, 7);
    personalView.load({ key: ws.me.user.id + ":" + period, period, label: ws.me.user.email,
      hoursUrl: "/api/hours?period=" + period + workQuery("&"), editUrl: "/api/manual-session" + workQuery("?") });
  }
  wsRefreshDay(true);
  wsOpenDialog("dlgDay", opener);
}
function wsDayData() {
  if (!ws.day) return null;
  const period = ws.day.date ? ws.day.date.slice(0, 7) : ws.period;
  if (!ws.day.userId) return ws.personal && ws.personal.period === period ? ws.personal : null;
  return ws.memberKey === wsMemberTarget(ws.day.userId, period).key ? ws.memberData : null;
}
function wsSourceLabel(s, ownerName) {
  if (s.entry) {
    const who = s.editor === "other" ? "a manager" : ws.day.userId ? ownerName : "you";
    return (s.entry === "edited" ? "Edited by " : "Added by ") + who;
  }
  if (s.start_reason === "manual" && s.end_reason === "manual") return "Started and ended by hand";
  return "Started: " + wsModel.reasonLabel(s.start_reason) + ". Ended: " + wsModel.reasonLabel(s.end_reason) + ".";
}
function wsDayStep(step) {
  if (!ws.day || !ws.day.date) return "";
  const date = wsModel.addDays(ws.day.date, step);
  return date.slice(0, 7) === ws.day.date.slice(0, 7) && date <= wsLocalDate() ? date : "";
}
function wsRefreshDay(force) {
  if (!ws.day || !ws.day.date || (!force && !$("dlgDay").open)) return;
  const body = $("dlgDayBody");
  const top = body.scrollTop;
  const focusKey = body.contains(document.activeElement) ? document.activeElement.dataset.key || "" : "";
  const finish = (html) => {
    body.innerHTML = html;
    body.scrollTop = top;
    wsSyncBusy();
    const again = focusKey && Array.from(body.querySelectorAll("[data-key]")).find((el) => el.dataset.key === focusKey && !el.disabled);
    if (again) again.focus({ preventScroll: true }); else if (focusKey) wsFocusFirst(body);
  };
  const data = wsDayData();
  const member = ws.day.userId ? wsMember(ws.day.userId) : null;
  const ownerName = member ? member.name : "";
  const editable = wsCanEdit();
  const step = (delta, label) => "<button type='button' class='ws-step' data-action='day-step' data-date='" + wsDayStep(delta) + "' data-key='day-step:" + delta + "' aria-label='" + label + "'" + (wsDayStep(delta) ? "" : " disabled") + ">" + wsChevron(delta < 0) + "</button>";
  let html = "<div class='ws-dialog-head'><div class='ws-day-head'>" + step(-1, "Previous day") + step(1, "Next day") + "<h2 id='dlgDayTitle'>" + wsEsc(wsModel.dayLabel(ws.day.date, true)) + "</h2></div><button type='button' class='text-button' data-close aria-label='Close'>&times;</button></div>" + (member ? "<p class='sub'>" + wsEsc(member.name) + "</p>" : "");
  if (!data) return finish(html + "<p class='sub' role='status'>Loading...</p><div id='dayMsg' class='ws-feedback' role='status'></div>");
  const duty = data.tzav8?.includes(ws.day.date);
  if (duty) html += "<p><strong>Tzav 8</strong></p>";
  const day = (data.recordedDays || []).find((d) => d.date === ws.day.date) || null;
  const entries = wsModel.dayEntries(data.sessions || [], day);
  if (!day) {
    const vacation = (member ? member.vacation : data.vacation) || [];
    html += "<p>No time recorded on this day." + (!duty && ws.day.date !== wsDataToday() && vacation.includes(ws.day.date) ? " The timesheet lists it as Vacation." : "") + "</p>";
  } else {
    html += "<div class='ws-day-summary'><div>Worked<strong>" + wsModel.duration(day.minutes) + "</strong></div><div>Breaks<strong>" + wsModel.shortDuration(day.breakMinutes) + "</strong></div>" +
      (day.paidLunchMinutes ? "<div>Paid lunch<strong>" + wsModel.shortDuration(day.paidLunchMinutes) + "</strong></div>" : "") + (day.overtimeMinutes ? "<div>Overtime<strong>" + wsModel.shortDuration(day.overtimeMinutes) + "</strong></div>" : "") + "</div>" +
      entries.map((e) => {
        if (e.kind === "break") {
          return "<div class='ws-timeline gap'><span class='time'>" + e.gap.start + " - " + e.gap.end + "</span><div><span class='what'>" + (e.gap.lunch ? "Lunch (inferred)" : e.gap.flagged ? "Long break flagged" : "Break") + "</span><small class='source'>" + wsEsc(wsModel.causeLabel(e.gap.cause)) + "</small></div><span class='dur'>" + wsModel.shortDuration(e.gap.minutes) + "</span>" +
            (wsCanAdd() ? "<button type='button' class='ws-gap-work' data-action='work-gap' data-start='" + e.gap.start + "' data-end='" + e.gap.end + "' data-key='work-gap:" + e.gap.start + "' data-edit-control aria-label='Add " + e.gap.start + " to " + e.gap.end + " as worked time'>Was working</button>" : "<span></span>") + "</div>";
        }
        const s = e.session;
        const notes = [wsSourceLabel(s, ownerName)];
        const long = wsModel.longSession(s);
        const warning = !long ? "" : "<p class='ws-long-note'>" + wsEsc("This session ran for " + wsModel.duration((Date.parse(s.sessionEndUtc) - Date.parse(s.sessionStartUtc)) / 60000) + ". Recording may have been left on. " + (wsIsTeam() || ws.mode === "personal" || ws.me.manager ? "Edit it, or save it as it is to clear this flag." : editable ? "Edit it if that is wrong." : "Tell your manager if that is wrong.")) + "</p>";
        if (e.overlaps) notes.push("Overlaps another session, counted once.");
        if (s.sessionStartUtc && s.startMin === 0 && Date.parse(s.sessionStartUtc) < s.startMs) notes.push("Started the previous day.");
        if (s.sessionEndUtc && s.endMin === 1440 && Date.parse(s.sessionEndUtc) > s.endMs) notes.push("Continues after midnight.");
        return "<div class='ws-timeline" + (s.entry ? " edited" : "") + (long ? " long" : "") + "'><span class='time'>" + s.start + " - " + s.end + "</span><div><span class='what'>Worked</span><small class='source'>" + wsEsc(notes.join(" ")) + "</small></div><span class='dur'>" + wsModel.shortDuration(s.minutes) + "</span>" +
          (editable ? "<button type='button' data-action='edit-session' data-id='" + wsEsc(s.id) + "' data-key='edit:" + wsEsc(s.id) + "' data-edit-control aria-label='Edit session " + s.start + " to " + s.end + "'>Edit</button>" : "<span></span>") + "</div>" + warning;
      }).join("");
  }
  if (day) html += projectDay(data);
  const ask = editable || member ? "" : wsAskManager(wsModel.dayLabel(ws.day.date, true));
  if (ask) html += "<p class='ws-note ws-ask'>Something wrong on this day?" + ask + "</p>";
  html += "<div id='dayMsg' class='ws-feedback' role='status'></div>" + (wsCanAdd() ? "<div class='ws-actions-row'><button type='button' data-action='add-session' data-key='add-session' data-edit-control>Add time on this day</button></div>" : "") +
    (day && day.breaks.length ? "<details class='ws-more'><summary>How breaks are counted</summary><p>" + BREAK_NOTE + "</p></details>" : "");
  finish(html);
}

// ---- edit / add session ----
async function wsOpenAddDay(userId, opener) {
  const version = ws.version;
  ws.day = { userId: userId || "", date: "" };
  if (userId) {
    const target = wsMemberTarget(userId);
    if (ws.memberKey !== target.key || !ws.memberData) await memberView.load(target);
  }
  if (version !== ws.version || !ws.day || ws.day.date) return;
  if (!wsDayData()) { ws.day = null; wsToast("Could not load that timesheet. Try again."); return; }
  wsOpenEdit("", opener);
}
function wsOpenEdit(sessionId, opener, gap = null) {
  if (sessionId ? !wsCanEdit() : !wsCanAdd()) return;
  const data = wsDayData();
  const segment = sessionId && data ? (data.sessions || []).find((s) => s.id === sessionId) : null;
  if (sessionId && !segment) return;
  let date = ws.day.date || (ws.period === wsCurrentPeriod() ? wsDataToday() : ""), start = "", end = "", overnight = false, tooLong = false, now = "", span = null;
  if (segment) {
    const a = wsModel.zonedParts(segment.sessionStartUtc, segment.timezone);
    const b = wsModel.zonedParts(segment.sessionEndUtc, segment.timezone);
    date = a.date; start = a.time; end = b.time; span = [a.date, b.date];
    overnight = b.date !== a.date;
    now = overnight ? wsModel.dayLabel(a.date) + " " + start + " to " + wsModel.dayLabel(b.date) + " " + end : wsModel.dayLabel(a.date, true) + " / " + start + " - " + end;
    tooLong = overnight && (!wsModel.isNextDay(a.date, b.date) || Date.parse(segment.sessionEndUtc) - Date.parse(segment.sessionStartUtc) > 86400000);
  }
  if (!segment && gap) { start = gap.start; end = gap.end; }
  ws.edit = { id: sessionId || "", armed: false, overlap: "", span };
  const member = ws.day.userId ? wsMember(ws.day.userId) : null;
  const sub = [member ? member.name : "", segment ? "currently " + now : ws.day.date ? wsModel.dayLabel(ws.day.date, true) : ""].filter(Boolean).join(" / ");
  $("dlgEditBody").innerHTML = wsDialogHead("dlgEditTitle", segment ? "Edit session" : "Add time") +
    (sub ? "<p class='sub'>" + wsEsc(sub) + "</p>" : "") +
    (tooLong ? "<p class='ws-notice'>This session runs longer than a day, so it cannot be edited here. Remove it and add the correct time instead.</p>" : "") +
    "<form id='editForm' novalidate>" +
    "<label for='editDate'>Date</label><input id='editDate' type='date' value='" + date + "' max='" + wsLocalDate() + "' required" + (ws.day.date || segment ? "" : " data-autofocus") + " />" +
    "<div class='ws-time-fields'><div><label for='editStart'>Started</label><input id='editStart' type='time' value='" + start + "' required" + (ws.day.date || segment ? " data-autofocus" : "") + " /></div>" +
    "<div><label for='editEnd'>Finished</label><input id='editEnd' type='time' value='" + end + "' required /></div></div>" +
    "<label class='ws-check'><input id='editOvernight' type='checkbox'" + (overnight ? " checked" : "") + " /> Finished after midnight, on the next day</label>" +
    "<p class='sub' style='margin-top:12px'>" + (segment
      ? "Saving replaces this session and marks it as edited. The original recording will not come back."
      : "This is marked as added by hand.") + (segment ? " Times are in " + wsEsc(segment.timezone) + "." : "") + "</p>" +
    "<div id='editMsg' class='ws-feedback' role='alert'></div>" +
    "<div class='ws-actions-row" + (segment ? " split" : "") + "'>" + (segment ? "<button type='button' class='danger' data-action='remove-session' data-edit-control>Remove session</button>" : "") +
    "<div class='ws-actions-end'><button type='button' data-close>Cancel</button><button type='submit' id='editSave' class='primary' data-edit-control" + (tooLong ? " data-blocked='1'" : "") + ">" + (segment ? "Save session" : "Add time") + "</button></div></div></form>";
  ws.messageTarget = "editMsg";
  $("editForm").addEventListener("submit", wsSubmitEdit);
  wsOpenDialog("dlgEdit", opener);
  wsSyncBusy();
}
function wsActiveView() { return ws.day && ws.day.userId ? memberView : personalView; }
/** Overlapping time is counted once, so adding it often means a wrong date or time. */
function wsEditOverlap(date, start, end, overnight) {
  const data = wsDayData(), next = wsModel.addDays(date, 1);
  const hits = (s, day, from, to) => s.date === day && s.startMin < to && from < s.endMin;
  return ((data && data.sessions) || []).find((s) => s.id !== ws.edit.id && (hits(s, date, wsModel.minutesOf(start), overnight ? 1440 : wsModel.minutesOf(end)) ||
    (overnight && hits(s, next, 0, wsModel.minutesOf(end))))) || null;
}
async function wsSubmitEdit(event) {
  event.preventDefault();
  const version = ws.version;
  const date = $("editDate").value, start = $("editStart").value, end = $("editEnd").value;
  const overnight = $("editOvernight").checked;
  if (!date || !start || !end) { wsFeedback("editMsg", "Enter a date, a start time and a finish time."); return; }
  if (date > wsLocalDate()) { wsFeedback("editMsg", "Choose today or an earlier date."); return; }
  if (!overnight && end <= start) { wsFeedback("editMsg", "The finish time must be after the start time. If you finished after midnight, tick the box above."); return; }
  if (overnight && end >= start) { wsFeedback("editMsg", "A session can be at most 24 hours long."); return; }
  const body = { date, start, end, overnight, timezone: Intl.DateTimeFormat().resolvedOptions().timeZone };
  const editing = ws.edit && ws.edit.id, span = ws.edit && ws.edit.span;
  if (editing ? !wsCanEdit() : !wsCanAdd()) return;
  if (editing) body.id = ws.edit.id;
  const clash = wsEditOverlap(date, start, end, overnight), key = date + start + end + overnight;
  if (clash && ws.edit.overlap !== key) {
    ws.edit.overlap = key;
    wsFeedback("editMsg", "This overlaps time already recorded from " + clash.start + " to " + clash.end + (clash.date === date ? "" : " on " + wsModel.dayLabel(clash.date)) + ". The overlap is counted once. Select " + $("editSave").textContent + " again to keep it.");
    return;
  }
  wsFeedback("editMsg", "Saving...", "ok");
  const saved = await wsActiveView().edit(editing ? "PATCH" : "POST", body);
  if (saved && version === ws.version) {
    const elsewhere = ws.page === "timesheets" && date.slice(0, 7) !== ws.period;
    wsCloseDialog("dlgEdit"); wsAfterEdit("Saved.", span, [date, date]);
    wsToast((editing ? "Saved " : "Added ") + start + " to " + end + " on " + wsModel.dayLabel(date) + ".");
    if (elsewhere) { wsCloseDialog("dlgDay"); wsShowMonth(date.slice(0, 7)); }
  }
}
async function wsRemoveSession(button) {
  const version = ws.version;
  if (!wsCanEdit() || !ws.edit || !ws.edit.id) return;
  if (!ws.edit.armed) {
    ws.edit.armed = true; button.textContent = "Confirm removal";
    wsFeedback("editMsg", "This removes the session from the timesheet. Select Confirm removal to continue.", "err");
    return;
  }
  const span = ws.edit.span;
  const removed = await wsActiveView().edit("DELETE", { id: ws.edit.id });
  if (removed && version === ws.version) { wsCloseDialog("dlgEdit"); wsAfterEdit("Session removed.", span); wsToast("Session removed."); }
}
/** Each span is the first and last date of a session as it was or as it is now. */
function wsAfterEdit(text, ...spans) {
  if (ws.day) wsFeedback("dayMsg", text, "ok");
  // Time after midnight, weekly overtime and time zones reach at most into the month next to a session.
  const touched = spans.filter(Boolean).map(([first, last]) => [wsModel.shiftPeriod(first.slice(0, 7), -1), wsModel.shiftPeriod(last.slice(0, 7), 1)]);
  ws.months = new Map(Array.from(ws.months).filter(([period]) => !touched.some(([from, to]) => period >= from && period <= to)));
  ws.annualKey = "";
  if (wsIsTeam()) wsLoadOverview(true);
  if (ws.page === "stats") wsLoadYear();
}
let wsToastTimer = 0;
function wsToast(text) {
  if ($("dlgDay").open) return;
  clearTimeout(wsToastTimer);
  $("wsToast").textContent = text; $("wsToast").classList.add("on");
  wsToastTimer = setTimeout(() => { $("wsToast").classList.remove("on"); $("wsToast").textContent = ""; }, 6000);
}

// ---- send ----
async function wsLoadRecipients(teamEndpoint) {
  const response = await api(teamEndpoint ? "/api/team/settings?organizationId=" + encodeURIComponent(orgId) : "/api/settings");
  const data = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(data.error || "Could not load recipients.");
  return data.recipients && data.recipients.length ? data.recipients : (data.defaultRecipients || []);
}
function wsReportMembers() {
  return (ws.overview ? ws.overview.members : []).filter((member) => member.stats.recordedDays > 0 || member.tzav8?.length);
}
/** Days without time are listed as Vacation, which payroll will act on, so name them before sending. */
function wsVacationFact(dates) {
  if (!dates || !dates.length) return "";
  const names = dates.slice(0, 4).map((date) => wsModel.dayLabel(date)).join("; ");
  return "Listed as Vacation: " + names + (dates.length > 4 ? "; and " + (dates.length - 4) + " more" : "");
}
function wsLongFact(days) {
  const long = (days || []).filter((day) => day.longSessionMinutes);
  return long.length ? "Check a " + wsModel.duration(Math.max(...long.map((day) => day.longSessionMinutes))) + " session: " + long.map((day) => wsModel.dayLabel(day.date)).join("; ") : "";
}
function wsOpenSendAll(opener) {
  if (!ws.overview) return;
  const version = ws.version;
  // Payroll should not get the same timesheet twice by default.
  ws.send = { selected: new Set(wsReportMembers().filter((m) => !(ws.overview.sent && ws.overview.sent[m.id])).map((m) => m.id)), recipients: null, error: "", done: false, period: ws.period };
  wsRenderSendAll();
  wsOpenDialog("dlgSend", opener);
  wsLoadRecipients(true).then((list) => { if (version !== ws.version) return; ws.send.recipients = list; wsUpdateSend(); })
    .catch((error) => { if (version !== ws.version) return; ws.send.error = error.message; wsUpdateSend(); });
}
function wsRenderSendAll() {
  const members = wsReportMembers();
  const excluded = ws.overview.members.length - members.length;
  const reference = wsModel.median(members.filter((m) => m.stats.recordedDays > 0).map((m) => m.stats.recordedDays));
  $("dlgSendBody").innerHTML = wsDialogHead("dlgSendTitle", "Send " + wsModel.monthLabel(ws.send.period) + " timesheets") + wsPeriodNotice() +
    "<form id='sendForm'><div class='ws-recipients'><span>To</span><strong id='sendRecipients'>Loading...</strong><button type='button' class='text-button' data-action='settings-delivery'>Change</button></div>" +
    "<div class='ws-select-head'><label class='ws-check' style='margin:0 !important'><input id='sendAll' type='checkbox'" + (members.length ? " checked" : " disabled") + " /> Everyone with time</label><span id='sendCount'></span></div>" +
    "<div class='ws-send-list'>" + (members.length ? members.map((m) => {
      const facts = wsModel.sendFacts(m, reference == null ? null : Math.round(reference));
      const sent = ws.overview.sent && ws.overview.sent[m.id];
      facts.unshift(...[sent ? "Already emailed " + wsStamp(sent) : "", wsLongFact(m.days), wsVacationFact(m.vacation)].filter(Boolean));
      if (m.documents?.length) facts.push("Payroll attachments: " + m.documents.length);
      if (m.tzav8?.length) facts.push("Tzav 8 days: " + m.tzav8.length);
      return "<div class='ws-send-row'><label class='ws-send-member'><input type='checkbox' data-send-member='" + wsEsc(m.id) + "'" + (ws.send.selected.has(m.id) ? " checked" : "") + " /><span><strong>" + wsEsc(m.name) + "</strong><small>" + m.stats.recordedDays + " day" + (m.stats.recordedDays === 1 ? "" : "s") + "</small>" +
        facts.map((f) => "<small class='fact'>" + wsEsc(f) + "</small>").join("") + "</span><span class='mono'>" + wsModel.duration(m.stats.workedMinutes) + "</span></label>" +
        "<button type='button' class='text-button' data-action='preview' data-user='" + wsEsc(m.id) + "' aria-label='Preview CSV for " + wsEsc(m.name) + "'>Preview</button></div>";
    }).join("") : "<p class='sub'>No timesheets with recorded time to send for this month.</p>") + "</div>" +
    "<div class='ws-send-total'><span>Selected</span><strong id='sendTotal'></strong></div>" +
    (excluded ? "<p class='sub'>" + excluded + " member" + (excluded === 1 ? " has" : "s have") + " no recorded time in this month and " + (excluded === 1 ? "is" : "are") + " left out.</p>" : "") +
    "<div class='ws-send-footer'><div id='sendMsg' class='ws-feedback' role='status'></div><div id='sendResults' class='ws-results'></div><div class='ws-actions-row split'><button type='button' id='teamPreviewConfirm' data-action='team-preview'>Preview email</button><div class='ws-actions-end'><button type='button' id='sendClose' data-close>Cancel</button><button type='submit' id='sendConfirm' class='primary'></button></div></div></div></form>";
  $("sendForm").addEventListener("submit", wsSubmitSendAll);
  $("sendAll").addEventListener("change", (event) => {
    ws.send.selected = event.target.checked ? new Set(wsReportMembers().map((m) => m.id)) : new Set();
    document.querySelectorAll("[data-send-member]").forEach((box) => { box.checked = event.target.checked; });
    wsUpdateSend();
  });
  document.querySelectorAll("[data-send-member]").forEach((box) => box.addEventListener("change", () => {
    if (box.checked) ws.send.selected.add(box.dataset.sendMember); else ws.send.selected.delete(box.dataset.sendMember);
    ws.send.done = false;
    wsUpdateSend();
  }));
  wsUpdateSend();
}
function wsUpdateSend() {
  if (!ws.send || !$("sendConfirm")) return;
  const total = wsReportMembers().length;
  const size = ws.send.selected.size;
  $("sendCount").textContent = size + " of " + total + " selected";
  $("sendTotal").textContent = wsModel.duration(wsReportMembers().filter((m) => ws.send.selected.has(m.id)).reduce((sum, m) => sum + m.stats.workedMinutes, 0));
  const all = $("sendAll");
  all.checked = size === total && total > 0;
  all.indeterminate = size > 0 && size < total;
  $("sendRecipients").textContent = ws.send.error ? ws.send.error : ws.send.recipients ? (ws.send.recipients.join(", ") || "Nobody yet. Add a recipient first.") : "Loading...";
  const button = $("sendConfirm");
  const again = size && wsReportMembers().some((m) => ws.send.selected.has(m.id) && ws.overview.sent && ws.overview.sent[m.id]);
  const allSent = total > 0 && wsReportMembers().every((m) => ws.overview.sent && ws.overview.sent[m.id]);
  if (!size && !ws.send.done && !ws.send.sending && allSent) wsFeedback("sendMsg", "Everyone here was already emailed. Select people to send again.", "loading");
  else if ($("sendMsg").classList.contains("loading")) wsFeedback("sendMsg", "");
  button.textContent = ws.send.sending ? "Sending..." : !size ? "Send timesheets" : "Send " + (again ? "again: " : "") + size + " timesheet" + (size === 1 ? "" : "s");
  button.hidden = ws.send.done;
  $("sendClose").textContent = ws.send.done ? "Done" : "Cancel";
  button.disabled = ws.send.done || ws.send.sending || size === 0 || !ws.send.recipients || ws.send.recipients.length === 0;
  $("teamPreviewConfirm").disabled = size === 0 || ws.send.sending;
}
async function wsSubmitSendAll(event) {
  event.preventDefault();
  const version = ws.version;
  if (!ws.send || ws.send.sending || ws.send.selected.size === 0) return;
  const userIds = wsReportMembers().filter((m) => ws.send.selected.has(m.id)).map((m) => m.id);
  ws.send.sending = true; wsUpdateSend();
  wsFeedback("sendMsg", "Sending...", "ok");
  $("sendResults").textContent = "";
  try {
    const response = await api("/api/team/send?organizationId=" + encodeURIComponent(orgId), { method: "POST", body: JSON.stringify({ period: ws.send.period, userIds }) });
    const data = await response.json().catch(() => ({}));
    if (version !== ws.version) return;
    if (!data.results) throw new Error(data.error || "Could not send timesheets.");
    const failed = data.results.filter((r) => !r.ok);
    ws.send.done = failed.length === 0;
    if (ws.overview.period === data.period) {
      ws.overview.sent = ws.overview.sent || {};
      for (const r of data.results) if (r.ok) ws.overview.sent[r.userId] = new Date().toISOString();
      wsRender();
    }
    wsFeedback("sendMsg", failed.length ? "The team email could not be sent." : wsModel.monthLabel(data.period) + " sent to " + data.recipients.join(", ") + ".", failed.length ? "err" : "ok");
    if (failed.length) {
      $("sendResults").textContent = "Not sent: " + failed.map((r) => { const m = wsMember(r.userId); return (m ? m.name : r.userId) + " (" + r.error + ")"; }).join(", ") + ". Select only these people to try again.";
      ws.send.selected = new Set(failed.map((r) => r.userId));
      document.querySelectorAll("[data-send-member]").forEach((box) => { box.checked = ws.send.selected.has(box.dataset.sendMember); });
    }
  } catch (error) {
    if (version !== ws.version) return;
    wsFeedback("sendMsg", error.message || "Could not send timesheets.");
  } finally {
    if (version === ws.version) { ws.send.sending = false; wsUpdateSend(); if (ws.send.done) $("sendClose").focus(); }
  }
}
function wsOpenPersonalSend(opener) {
  if (!ws.personal) return;
  const version = ws.version, data = ws.personal;
  ws.send = { period: ws.period, sending: false, done: false };
  const facts = [data.sent ? "Already emailed " + wsStamp(data.sent) : "", wsLongFact(data.recordedDays), wsVacationFact(data.vacation)].filter(Boolean);
  $("dlgSendBody").innerHTML = wsDialogHead("dlgSendTitle", "Send your " + wsModel.monthLabel(ws.period) + " timesheet") + wsPeriodNotice() +
    "<div class='ws-day-summary'><div>Worked<strong>" + wsModel.duration(data.totalMinutes) + "</strong></div><div>Days<strong>" + data.activeDays + "</strong></div>" + (data.tzav8?.length ? "<div>Tzav 8 days<strong>" + data.tzav8.length + "</strong></div>" : "") + "</div>" +
    facts.map((fact) => "<p class='ws-fact'>" + wsEsc(fact) + "</p>").join("") +
    wsDutyFiles(data.documents) + "<form id='personalSendForm'><div class='ws-recipients'><span>To</span><strong id='sendRecipients'>Loading...</strong><button type='button' class='text-button' data-action='settings-delivery'>Change</button></div>" +
    "<p class='sub'>The email has a day-by-day CSV attached.</p>" +
    "<div id='sendMsg' class='ws-feedback' role='status'></div>" +
    "<div class='ws-actions-row split'><button type='button' data-action='preview' data-user=''>Preview CSV</button><div class='ws-actions-end'><button type='button' id='personalSendClose' data-close>Cancel</button><button type='submit' id='personalSendConfirm' class='primary' disabled>Send timesheet</button></div></div></form>";
  $("personalSendForm").addEventListener("submit", async (event) => {
    event.preventDefault();
    const button = $("personalSendConfirm");
    button.disabled = true;
    wsFeedback("sendMsg", "Sending...", "ok");
    try {
      const response = await api("/api/send?period=" + ws.send.period, { method: "POST" });
      const result = await response.json().catch(() => ({}));
      if (version !== ws.version) return;
      if (!response.ok) throw new Error(result.error || "Could not send the timesheet.");
      wsFeedback("sendMsg", wsModel.monthLabel(result.period) + " sent to " + $("sendRecipients").textContent + ".", "ok");
      button.hidden = true; $("personalSendClose").textContent = "Done"; $("personalSendClose").focus();
      if (ws.personal && ws.personal.period === result.period) { ws.personal.sent = new Date().toISOString(); wsRender(); }
    } catch (error) {
      if (version !== ws.version) return;
      wsFeedback("sendMsg", error.message || "Could not send the timesheet.");
      button.disabled = false;
    }
  });
  wsOpenDialog("dlgSend", opener);
  wsLoadRecipients(emailMode === "manager").then((list) => {
    if (version !== ws.version) return;
    $("sendRecipients").textContent = list.join(", ") || "Nobody yet. Add a recipient first.";
    $("personalSendConfirm").disabled = list.length === 0;
  }).catch((error) => { if (version === ws.version) $("sendRecipients").textContent = error.message; });
}

// ---- CSV preview ----
function wsCsvPreview(text) {
  if (!text.trim()) return "<p class='sub'>No sessions recorded for this month.</p>";
  const rows = text.trim().split(String.fromCharCode(10)).map(pvParseLine);
  const head = rows[0];
  return "<div class='pv-scroll'><table class='pv'><thead><tr>" + head.map((h) => "<th" + (/break/i.test(h) ? " class='wrap'" : "") + ">" + wsEsc(h) + "</th>").join("") + "</tr></thead><tbody>" +
    rows.slice(1).filter((cells) => cells.join("") !== "").map((cells) => "<tr" + (cells.indexOf("Total") !== -1 ? " class='pv-total'" : cells.indexOf("Vacation") !== -1 ? " class='pv-vac'" : "") + ">" +
      head.map((h, i) => "<td" + (/break/i.test(h) ? " class='wrap'" : "") + ">" + wsEsc(cells[i] || "") + "</td>").join("") + "</tr>").join("") + "</tbody></table></div>";
}
async function wsOpenTeamPreview(opener) {
  if (!ws.send || !ws.send.selected.size) return;
  const version = ws.version;
  const title = "Team email files · " + wsModel.monthLabel(ws.send.period);
  $("dlgPreviewBody").innerHTML = wsDialogHead("dlgPreviewTitle", title) + "<p class='sub' role='status'>Loading...</p>";
  wsOpenDialog("dlgPreview", opener);
  let html;
  try {
    const response = await api("/api/team/preview-bundle?organizationId=" + encodeURIComponent(orgId), {
      method: "POST", body: JSON.stringify({ period: ws.send.period, userIds: wsReportMembers().filter((m) => ws.send.selected.has(m.id)).map((m) => m.id) }),
    });
    const data = await response.json();
    if (!response.ok) throw new Error(data.error || "Could not load the preview.");
    html = "<p class='sub'>" + data.files.length + " file" + (data.files.length === 1 ? "" : "s") + " in one email per recipient.</p>" +
      data.files.map((file, fileIndex) => !file.sheets.length ? "<p>Attachment / " + wsEsc(file.filename) + "</p>" : "<h3>" + wsEsc(file.filename) + "</h3><div class='ws-sheet-tabs' role='tablist' aria-label='" + wsEsc(file.filename) + " sheets'>" +
        file.sheets.map((sheet, i) => "<button type='button' role='tab' id='sheet-tab-" + fileIndex + "-" + i + "' aria-controls='sheet-panel-" + fileIndex + "-" + i + "' aria-selected='" + (i === 0) + "' data-action='preview-sheet' data-file='" + fileIndex + "' data-sheet='" + i + "'>" + wsEsc(sheet.name) + "</button>").join("") + "</div>" +
        file.sheets.map((sheet, i) => "<section role='tabpanel' id='sheet-panel-" + fileIndex + "-" + i + "' aria-labelledby='sheet-tab-" + fileIndex + "-" + i + "' data-preview-file='" + fileIndex + "' data-preview-sheet='" + i + "'" + (i ? " hidden" : "") + "><div class='pv-scroll'><table class='pv'><tbody>" +
          sheet.rows.map((row) => "<tr>" + row.map((value) => "<td" + (row.length === 1 ? " colspan='" + Math.max(...sheet.rows.map((r) => r.length)) + "'" : "") + ">" + wsEsc(value) + "</td>").join("") + "</tr>").join("") + "</tbody></table></div></section>").join("")).join("") +
      "<details><summary>Email summary</summary><pre style='white-space:pre-wrap'>" + wsEsc(data.text) + "</pre></details>";
  } catch (error) { html = "<p class='ws-feedback err'>" + wsEsc(error.message || "Could not load the preview.") + "</p>"; }
  if (version === ws.version && $("dlgPreview").open) $("dlgPreviewBody").innerHTML = wsDialogHead("dlgPreviewTitle", title) + html;
}
async function wsOpenPreview(userId, opener) {
  const version = ws.version;
  const member = userId ? wsMember(userId) : null;
  const title = "Preview · " + (member ? member.name + " · " : "") + wsModel.monthLabel(ws.period);
  $("dlgPreviewBody").innerHTML = wsDialogHead("dlgPreviewTitle", title) + "<p class='sub' role='status'>Loading...</p>";
  wsOpenDialog("dlgPreview", opener);
  const url = userId
    ? "/api/team/preview?organizationId=" + encodeURIComponent(orgId) + "&userId=" + encodeURIComponent(userId) + "&period=" + ws.period
    : "/preview?period=" + ws.period + workQuery("&");
  let html;
  try {
    const response = await api(url);
    if (!response.ok) throw new Error();
    html = wsCsvPreview(await response.text());
  } catch { html = "<p class='ws-feedback err'>Could not load the preview.</p>"; }
  if (html.includes("<table")) html += "<div class='ws-actions-row'><a class='btn' href='" + wsEsc(url) + "' download='" + wsEsc("clocked-" + ws.period + (member ? "-" + member.name.replace(/[^\p{L}\p{N}]+/gu, "-") : "") + ".csv") + "'>Download CSV</a></div>";
  if (version === ws.version && $("dlgPreview").open) $("dlgPreviewBody").innerHTML = wsDialogHead("dlgPreviewTitle", title) + html;
}

// ---- settings ----
function wsShow(id, visible) { $(id).classList.toggle("hidden", !visible); }
let settingsScope = "personal";
let timePolicyVersion = 0;
let workerPermissionsVersion = 0;
function wsInvalidateSettings() {
  ++timePolicyVersion;
  ++workerPermissionsVersion;
  $("workerPermissionsFields").disabled = true; $("saveWorkerPermissions").disabled = true;
  $("timePolicyFields").disabled = true; $("saveTimePolicy").disabled = true;
  emailSettingsContext = null; ++emailLoadVersion; ++hoursLoadVersion; ++inactivityLoadVersion;
  $("saveEmail").disabled = true; $("saveWorkingHours").disabled = true; $("saveInactivity").disabled = true;
}
function wsSelectSettings(scope) {
  wsInvalidateSettings();
  const canManage = wsIsTeam() && isManagerRoleC(orgRole);
  const team = scope === "team" && canManage;
  settingsScope = team ? "team" : "personal";
  $("settingsTeamTab").hidden = !canManage; wsShow("settingsTeamTab", canManage);
  for (const name of ["Personal", "Team"]) {
    const selected = name === (team ? "Team" : "Personal");
    $("settings" + name + "Tab").setAttribute("aria-selected", String(selected));
    $("settings" + name + "Tab").tabIndex = selected ? 0 : -1;
    $("settings" + name + "Panel").hidden = !selected;
  }
  document.querySelector("#dlgSettings [role=tablist]").hidden = !canManage;
  $("settingsPersonalPanel").appendChild($("managerTracking"));
  for (const id of ["setMyHours", "setDesktop", "setPrivacy", "setTeamCreate", "setOperator"]) $("settingsPersonalPanel").appendChild($(id));
  for (const id of ["setWorkingHours", "setWorkerPermissions", "setTimePolicy", "setInactivity", "setPlan"]) $("settingsTeamPanel").appendChild($(id));
  $(team ? "teamDeliverySlot" : "personalDeliverySlot").appendChild($("setDelivery"));
  $("emailTitle").textContent = "Timesheet delivery";
  $("emailMsg").textContent = "";
  wsShow("emailEdit", false); wsShow("emailReadonly", true);
  $("emailReadonly").textContent = "Loading delivery settings...";
  wsShow("setWorkingHours", canManage); wsShow("setInactivity", canManage); wsShow("setPlan", canManage);
  wsShow("setTimePolicy", canManage); wsShow("setWorkerPermissions", canManage);
  const ownsSingle = ws.mode === "personal" && orgPlanKey === "single" && !!orgId && isManagerRoleC(orgRole);
  wsShow("setTeamCreate", ws.mode === "personal" && (ws.me.operator || ownsSingle));
  wsShow("setOperator", !!ws.me.operator);
  // Only a team manager assigns hours, so there is nothing to show without a team.
  wsShow("setMyHours", ws.mode !== "personal");
  if (team) {
    $("planSummary").textContent = (orgPlanKey === "enterprise" ? "Enterprise" : "Team") + " \u00b7 " + memberCount + (orgCap >= 1000000 ? "" : " of " + orgCap) + " member seats used";
    $("teamHoursSlot").appendChild($("workingHoursEditor"));
    $("hoursTargetField").classList.add("hidden"); $("hoursTarget").value = "";
    loadWorkingHoursEditor(); loadInactivityEditor(); wsLoadTimePolicy(); wsLoadWorkerPermissions();
  } else loadWorkingHoursSummary();
  loadEmailSettings(team || ownsSingle ? { kind: "team", path: "/api/team/settings?organizationId=" + encodeURIComponent(orgId) } : { kind: "personal", path: "/api/settings" });
}
$("settingsPersonalTab").onclick = () => wsSelectSettings("personal");
function wsSyncOvertime() {
  const mode = $("overtimeMode").value;
  $("overtimeThresholdField").hidden = mode === "disabled";
  $("overtimeThreshold").disabled = mode === "disabled";
  $("overtimeThreshold").max = mode === "weekly" ? "168" : "24";
  document.querySelector("label[for='overtimeThreshold']").textContent = "Overtime starts after worked hours per " + (mode === "weekly" ? "week" : "day");
}
$("overtimeMode").onchange = () => {
  $("overtimeThreshold").value = $("overtimeMode").value === "weekly" ? "40" : "8";
  wsSyncOvertime();
};
async function wsLoadTimePolicy() {
  const version = ++timePolicyVersion;
  $("timePolicyFields").disabled = true; $("saveTimePolicy").disabled = true;
  wsFeedback("timePolicyMsg", "Loading lunch and overtime settings...", "loading");
  try {
    const response = await api("/api/team/time-policy?organizationId=" + encodeURIComponent(orgId));
    const data = await response.json();
    if (version !== timePolicyVersion) return;
    if (!response.ok) throw new Error(data.error || "Could not load settings. Reopen Team settings to retry.");
    $("paidLunchMinutes").value = data.policy.paidLunchMinutes;
    $("lunchMinMinutes").value = data.policy.lunchMinMinutes;
    $("lunchMaxMinutes").value = data.policy.lunchMaxMinutes;
    $("longBreakMinutes").value = data.policy.longBreakMinutes;
    $("overtimeMode").value = data.policy.overtime.mode;
    $("overtimeThreshold").value = data.policy.overtime.mode === "disabled" ? "8" : String(data.policy.overtime.thresholdMinutes / 60);
    wsSyncOvertime();
    $("timePolicyFields").disabled = false; $("saveTimePolicy").disabled = false;
    wsFeedback("timePolicyMsg", "");
  } catch (error) { if (version === timePolicyVersion) wsFeedback("timePolicyMsg", error.message || "Could not load settings.", "err"); }
}
$("timePolicyForm").onsubmit = async (event) => {
  event.preventDefault();
  if ($("saveTimePolicy").disabled || settingsScope !== "team" || !wsIsTeam() || !isManagerRoleC(orgRole)) return;
  const version = timePolicyVersion;
  const organization = orgId;
  const mode = $("overtimeMode").value;
  const policy = { paidLunchMinutes: Number($("paidLunchMinutes").value), lunchMinMinutes: Number($("lunchMinMinutes").value), lunchMaxMinutes: Number($("lunchMaxMinutes").value), longBreakMinutes: Number($("longBreakMinutes").value), overtime: mode === "disabled" ? { mode } : { mode, thresholdMinutes: Math.round(Number($("overtimeThreshold").value) * 60) } };
  $("timePolicyFields").disabled = true; $("saveTimePolicy").disabled = true;
  wsFeedback("timePolicyMsg", "Saving...", "loading");
  try {
    const response = await api("/api/team/time-policy?organizationId=" + encodeURIComponent(organization), { method: "POST", body: JSON.stringify(policy) });
    const data = await response.json();
    if (version !== timePolicyVersion) return;
    if (!response.ok) throw new Error(data.error || "Could not save settings.");
    wsFeedback("timePolicyMsg", "Saved. Team timesheets now use these rules.", "ok");
    ++ws.annualVersion; ws.annual = null; ws.annualKey = ""; ws.annualLoading = false;
    ws.memberData = null; ws.memberKey = "";
    await wsLoadOverview(true);
    if (ws.page === "stats") wsLoadYear(true);
  } catch (error) { if (version === timePolicyVersion) wsFeedback("timePolicyMsg", error.message || "Could not save settings.", "err"); }
  finally {
    if (version === timePolicyVersion) { $("timePolicyFields").disabled = false; $("saveTimePolicy").disabled = false; }
  }
};
async function wsLoadWorkerPermissions() {
  const version = ++workerPermissionsVersion;
  $("workerPermissionsFields").disabled = true; $("saveWorkerPermissions").disabled = true;
  wsFeedback("workerPermissionsMsg", "Loading worker permissions...", "loading");
  try {
    const response = await api("/api/team/worker-permissions?organizationId=" + encodeURIComponent(orgId));
    const data = await response.json();
    if (version !== workerPermissionsVersion) return;
    if (!response.ok) throw new Error(data.error || "Could not load worker permissions.");
    $("workerEditPermission").value = data.permission;
    $("teamDutyEnabled").checked = !!data.tzav8Enabled;
    $("workerPermissionsFields").disabled = false; $("saveWorkerPermissions").disabled = false;
    wsFeedback("workerPermissionsMsg", "");
  } catch (error) { if (version === workerPermissionsVersion) wsFeedback("workerPermissionsMsg", error.message, "err"); }
}
$("workerPermissionsForm").onsubmit = async (event) => {
  event.preventDefault();
  if ($("saveWorkerPermissions").disabled || settingsScope !== "team" || !wsIsTeam() || !isManagerRoleC(orgRole)) return;
  const version = workerPermissionsVersion;
  const organization = orgId;
  $("workerPermissionsFields").disabled = true; $("saveWorkerPermissions").disabled = true;
  wsFeedback("workerPermissionsMsg", "Saving...", "loading");
  try {
    const response = await api("/api/team/worker-permissions?organizationId=" + encodeURIComponent(organization), {
      method: "POST", body: JSON.stringify({ permission: $("workerEditPermission").value, tzav8Enabled: $("teamDutyEnabled").checked })
    });
    const data = await response.json();
    if (version !== workerPermissionsVersion) return;
    if (!response.ok) throw new Error(data.error || "Could not save worker permissions.");
    if (wsPrimaryMembership(ws.me.orgs)?.organizationId === organization) ws.me.tzav8Enabled = !!data.tzav8Enabled;
    ws.memberKey = ""; ws.annualKey = ""; await wsLoadOverview(true);
    wsFeedback("workerPermissionsMsg", "Saved. Workers will see the new controls when they reload.", "ok");
  } catch (error) { if (version === workerPermissionsVersion) wsFeedback("workerPermissionsMsg", error.message, "err"); }
  finally {
    if (version === workerPermissionsVersion) { $("workerPermissionsFields").disabled = false; $("saveWorkerPermissions").disabled = false; }
  }
};
$("settingsTeamTab").onclick = () => wsSelectSettings("team");
$("dlgSettings").querySelector("[role=tablist]").addEventListener("keydown", (event) => {
  if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
  event.preventDefault();
  wsSelectSettings(event.key === "Home" ? "personal" : event.key === "End" ? "team" : settingsScope === "personal" ? "team" : "personal");
  $(settingsScope === "team" ? "settingsTeamTab" : "settingsPersonalTab").focus();
});
for (const id of ["dlgSettings", "dlgMember"]) $(id).addEventListener("close", () => {
  wsInvalidateSettings();
  // Overtime rules, the time zone or the team may have changed, and a save may still be running.
  ws.months = new Map(); ws.annualKey = "";
});
function wsOpenSettings(opener, section) {
  $("dlgSettingsTitle").textContent = "Settings";
  wsSelectSettings(wsIsTeam() && section !== "setDesktop" ? "team" : "personal");
  for (const panel of $("dlgSettings").querySelectorAll("details")) panel.open = false;
  loadToken();
  if (section) $(section).open = true;
  wsOpenDialog("dlgSettings", opener);
  if (section) { $(section).scrollIntoView({ block: "nearest" }); $(section).querySelector("summary").focus({ preventScroll: true }); }
}
new MutationObserver(() => { if ($("emailMsg").classList.contains("ok") && ws.me) wsLoadDelivery(); })
  .observe($("emailMsg"), { attributes: true, attributeFilter: ["class"] });
new MutationObserver(() => { if ($("inactivityMsg").classList.contains("ok")) wsLoadPolicy(); })
  .observe($("inactivityMsg"), { attributes: true, attributeFilter: ["class"] });

function wsOpenMemberSettings(id, opener) {
  const m = wsMember(id);
  if (!m || !wsIsTeam() || !isManagerRoleC(orgRole)) return;
  wsInvalidateSettings();
  ws.settingsMember = id;
  $("dlgMemberTitle").textContent = m.name;
  $("memberSettingsSub").textContent = m.email + " · " + (wsRoleTag(m.role) || "Worker");
  const target = $("hoursTarget");
  if (!Array.from(target.options).some((o) => o.value === id)) target.add(new Option(m.name, id));
  target.value = id;
  $("hoursTargetField").classList.add("hidden");
  $("memberHoursSlot").appendChild($("workingHoursEditor"));
  loadWorkingHoursEditor();
  const self = m.id === ws.me.user.id;
  $("memberRemoveSection").classList.toggle("hidden", self || (wsRoleTag(m.role) === "Owner" && wsRoleTag(orgRole) !== "Owner"));
  $("memberRemoveSection").open = false;
  $("memberRemove").textContent = "Remove from team";
  $("memberRemove").dataset.armed = "";
  wsFeedback("memberRemoveMsg", "");
  wsOpenDialog("dlgMember", opener);
}
$("memberRemove").addEventListener("click", async () => {
  const version = ws.version;
  const m = wsMember(ws.settingsMember);
  if (!m) return;
  const button = $("memberRemove");
  if (!button.dataset.armed) { button.dataset.armed = "1"; button.textContent = "Confirm removal of " + m.name; return; }
  button.disabled = true;
  try {
    const response = await api("/api/auth/organization/remove-member", { method: "POST", body: JSON.stringify({ memberIdOrEmail: m.email, organizationId: orgId }) });
    const data = await response.json().catch(() => ({}));
    if (version !== ws.version) return;
    if (!response.ok) throw new Error(data.message || data.error || "Could not remove member.");
    ws.expanded.delete(m.id);
    wsCloseDialog("dlgMember");
    if ($("dlgSheet").open && ws.sheetId === m.id) wsCloseDialog("dlgSheet");
    wsLoadOverview(true);
  } catch (error) {
    if (version !== ws.version) return;
    wsFeedback("memberRemoveMsg", error.message);
  } finally { button.disabled = false; }
});

// ---- invitations ----
function wsOpenInvite(opener) {
  $("inviteForm").reset();
  $("inviteLinkBox").classList.add("hidden");
  const full = orgCap < 1000000 && memberCount >= orgCap;
  $("inviteBtn").disabled = full;
  wsFeedback("inviteMsg", full ? "Your team is full (" + memberCount + " of " + orgCap + " seats)." : "", "err");
  wsRenderPending();
  wsOpenDialog("dlgInvite", opener);
  wsLoadPending();
}
function wsRenderPending() {
  const box = $("pendingInvites");
  if (ws.pending === null) { box.innerHTML = "<p class='sub'>Could not load pending invitations.</p>"; return; }
  if (!ws.pending.length) { box.innerHTML = "<p class='sub'>No pending invitations.</p>"; return; }
  box.innerHTML = ws.pending.map((inv) => "<div class='ws-invite-row'><div><span>" + wsEsc(inv.email) + "</span><small>" + (String(inv.role || "").includes("admin") ? "Manager" : "Worker") +
    (inv.expiresAt ? " · expires " + wsEsc(new Date(inv.expiresAt).toLocaleDateString()) : "") + "</small></div>" +
    "<div class='ws-actions-end'><button type='button' class='text-button' data-action='copy-invite' data-id='" + wsEsc(inv.id) + "' aria-label='Copy the invitation link for " + wsEsc(inv.email) + "'>Copy link</button><button type='button' class='text-button' data-action='cancel-invite' data-id='" + wsEsc(inv.id) + "' aria-label='Cancel the invitation for " + wsEsc(inv.email) + "'>Cancel</button></div></div>").join("");
}
$("inviteForm").addEventListener("submit", async (event) => {
  event.preventDefault();
  const version = ws.version;
  const email = $("inviteEmail").value.trim();
  $("inviteLinkBox").classList.add("hidden");
  if (!email || !$("inviteEmail").checkValidity()) { wsFeedback("inviteMsg", "Enter a valid email to invite."); return; }
  $("inviteBtn").disabled = true;
  try {
    const response = await api("/api/auth/organization/invite-member", { method: "POST", body: JSON.stringify({ email, role: $("inviteRole").value, organizationId: orgId }) });
    const data = await response.json().catch(() => ({}));
    if (version !== ws.version) return;
    if (!response.ok) throw new Error(data.message || data.error || "Could not create invite.");
    const id = data.id || (data.invitation && data.invitation.id) || "";
    if (id) {
      $("inviteLink").value = location.origin + "/?invitation=" + id;
      $("inviteLinkBox").classList.remove("hidden");
      wsFeedback("inviteMsg", "An invitation is on its way to " + email + ". If it does not arrive, send them this private link.", "ok");
    } else wsFeedback("inviteMsg", "Invitation sent to " + email + ".", "ok");
    $("inviteEmail").value = "";
    wsLoadPending();
  } catch (error) {
    if (version !== ws.version) return;
    wsFeedback("inviteMsg", error.message || "Could not create invite.");
  } finally { if (version === ws.version) $("inviteBtn").disabled = orgCap < 1000000 && memberCount >= orgCap; }
});
async function wsCopyInvite(id, button) {
  const link = location.origin + "/?invitation=" + id;
  try { await navigator.clipboard.writeText(link); button.textContent = "Copied"; }
  catch { $("inviteLink").value = link; $("inviteLinkBox").classList.remove("hidden"); $("inviteLink").select(); }
}
$("copyInvite").addEventListener("click", async () => {
  try { await navigator.clipboard.writeText($("inviteLink").value); wsFeedback("inviteMsg", "Invite link copied. Only share it with the person you invited.", "ok"); }
  catch { $("inviteLink").select(); }
});
async function wsCancelInvite(id, button) {
  const version = ws.version;
  button.disabled = true;
  try {
    const response = await api("/api/auth/organization/cancel-invitation", { method: "POST", body: JSON.stringify({ invitationId: id }) });
    if (!response.ok) throw new Error();
  } catch { if (version !== ws.version) return; wsFeedback("inviteMsg", "Could not cancel that invitation."); button.disabled = false; return; }
  if (version !== ws.version) return;
  wsLoadPending();
}

$("teamCreateBtn").onclick = async () => {
  const name = ($("teamCreateName").value || "").trim();
  $("teamCreateMsg").textContent = ""; $("teamCreateMsg").className = "msg";
  $("teamCreateBtn").disabled = true;
  try {
    const response = await api("/api/team/create", { method: "POST", body: JSON.stringify({ name }) });
    const data = await response.json().catch(() => ({}));
    if (!response.ok) throw new Error(data.error || "Could not create team.");
    $("teamCreateName").value = "";
    wsCloseDialog("dlgSettings");
    const me = await fetchMe();
    if (me) await startWorkspace(me);
  } catch (error) {
    $("teamCreateMsg").textContent = error.message; $("teamCreateMsg").className = "msg err";
  } finally { $("teamCreateBtn").disabled = false; }
};

// ---- account ----
function wsOpenAccount(opener) {
  const membership = wsIsTeam() ? { name: orgName, role: orgRole } : ws.mode === "worker" ? wsPrimaryMembership(ws.me.orgs || []) : null;
  const org = membership ? membership.name + " · " + (wsRoleTag(membership.role) || "Worker") : "Personal account";
  $("dlgAccountBody").innerHTML = wsDialogHead("dlgAccountTitle", "Your account") +
    "<p class='sub'>" + wsEsc(ws.me.user.email) + "</p><div class='ws-plan'><span>" + wsEsc(org) + "</span></div>" +
    (ws.me.work?.teams.length ? "<div class='ws-plan'><span>New time goes to " + wsEsc(ws.me.work.teams.find((t) => t.id === ws.me.work.active)?.name || "Personal") + "</span> <button type='button' class='text-button' data-action='work'>Switch or move hours</button></div>" : "") +
    "<div class='ws-actions-row'><button type='button' data-close>Close</button><button type='button' class='primary' data-action='signout'>Sign out</button></div>";
  wsOpenDialog("dlgAccount", opener);
}

let wsBrush = null;
$("wsMain").addEventListener("pointerdown", (event) => {
  if (event.pointerType === "touch" || event.button !== 0) return;
  const cell = event.target.closest(".ws-cal button[data-date]");
  if (!cell) return;
  wsBrush = { start: cell.dataset.date, end: cell.dataset.date, x: event.clientX, y: event.clientY, moved: false };
});
document.addEventListener("pointermove", (event) => {
  if (!wsBrush) return;
  const cell = document.elementFromPoint(event.clientX, event.clientY)?.closest(".ws-cal [data-date]");
  const moved = wsBrush.moved || Math.hypot(event.clientX - wsBrush.x, event.clientY - wsBrush.y) > 5;
  // Compares the element, not its date, so a chart redrawn during the drag is marked again.
  if (moved === wsBrush.moved && (!cell || cell === wsBrush.cell)) return;
  if (cell) { wsBrush.cell = cell; wsBrush.end = cell.dataset.date; }
  wsBrush.moved = moved;
  if (wsBrush.moved) {
    const first = [wsBrush.start, wsBrush.end].sort()[0], last = [wsBrush.start, wsBrush.end].sort()[1];
    document.querySelectorAll(".ws-cal button[data-date]").forEach((cell) => cell.classList.toggle("brushed", cell.dataset.date >= first && cell.dataset.date <= last));
  }
});
document.addEventListener("pointerup", () => {
  if (!wsBrush) return;
  const brush = wsBrush; wsBrush = null;
  if (brush.moved) { ws.suppressClick = true; wsSetWindow(brush.start, brush.end); setTimeout(() => { ws.suppressClick = false; }, 0); }
});
document.addEventListener("pointercancel", () => { wsBrush = null; document.querySelectorAll(".brushed").forEach((cell) => cell.classList.remove("brushed")); });

// ---- events ----
$("wsMain").addEventListener("keydown", (event) => {
  const chart = event.target.closest(".ws-cal");
  if (!chart) return;
  const cells = Array.from(chart.querySelectorAll("button[data-date]")).sort((a, b) => a.dataset.date.localeCompare(b.dataset.date));
  const index = cells.indexOf(event.target);
  const steps = { ArrowRight: 7, ArrowLeft: -7, ArrowDown: 1, ArrowUp: -1 };
  let next;
  if (event.key === "Home") next = 0;
  else if (event.key === "End") next = cells.length - 1;
  else if (event.key in steps) next = Math.max(0, Math.min(cells.length - 1, index < 0 ? 0 : index + steps[event.key]));
  else return;
  event.preventDefault();
  if (cells[next]) cells[next].focus();
});
$("wsMain").addEventListener("toggle", (event) => {
  const week = event.target.dataset.week;
  if (!week) return;
  if (!ws.weekStates) ws.weekStates = new Map();
  ws.weekStates.set(week, event.target.open);
}, true);
$("workspace").addEventListener("click", (event) => {
  const el = event.target.closest("[data-action], [data-page]");
  if (!el || !$("workspace").contains(el)) return;
  if (ws.suppressClick) { event.preventDefault(); return; }
  if (el.dataset.page) {
    if (ws.page !== el.dataset.page) { ws.page = el.dataset.page; wsSyncUrl(true); wsRender(); wsLoadPage(); window.scrollTo(0, 0); }
    return;
  }
  const action = el.dataset.action;
  if (action === "zoom-apply") {
    const start = $("wsZoomStart"), end = $("wsZoomEnd");
    if (start.reportValidity() && end.reportValidity()) wsSetWindow(start.value, end.value);
  } else if (action === "month-step") wsShowMonth(wsModel.shiftPeriod(ws.period, Number(el.dataset.step)));
  else if (action === "month-now") wsShowMonth(wsCurrentPeriod());
  else if (action === "day-step") { const day = ws.day; if (day && el.dataset.date) { ws.day = { userId: day.userId, date: el.dataset.date }; wsRefreshDay(true); } }
  else if (action === "attention") { ws.attention = !ws.attention; ws.rosterPage = 0; ws.untrackedPage = 0; wsRender(); }
  else if (action === "go-mine") startWorkspace(ws.me, "@mine", true);
  else if (action === "go-team") startWorkspace(ws.me, ws.lastTeam, true);
  else if (action === "check-device") wsCheckDevice(el);
  else if (action === "work") { wsCloseDialog("dlgAccount"); $("workOpen").click(); }
  else if (action === "copy-invite") wsCopyInvite(el.dataset.id, el);
  else if (action === "reload-year") wsLoadYear(true);
  else if (action === "year-team-day") wsOpenYearTeamDay(el.dataset.date, el);
  else if (action === "toggle-member") {
    const wasOpen = ws.expanded.has(el.dataset.id);
    ws.expanded.clear();
    if (!wasOpen) ws.expanded.add(el.dataset.id);
    wsSyncUrl(true);
    wsRenderRoster();
    const again = document.querySelector("#wsRosterBody [data-key='member:" + el.dataset.id + "']");
    if (again && el.classList.contains("ws-person-toggle")) again.focus({ preventScroll: true });
  } else if (action === "roster-page") {
    const group = el.dataset.group;
    if (group === "tracked") { ws.rosterPage = Number(el.dataset.index); ws.expanded.clear(); }
    else ws.untrackedPage = Number(el.dataset.index);
    wsRenderRoster();
    const target = $(group === "tracked" ? "wsRosterBody" : "wsUntracked");
    target.tabIndex = -1;
    target.focus({ preventScroll: true });
    target.scrollIntoView({ block: "start" });
  } else if (action === "send-all") wsOpenSendAll(el);
  else if (action === "personal-send") wsOpenPersonalSend(el);
  else if (action === "invite") wsOpenInvite(el);
  else if (action === "cancel-invite") wsCancelInvite(el.dataset.id, el);
  else if (action === "open-day") wsOpenDay(el.dataset.user, el.dataset.date, el);
  else if (action === "open-sheet") wsOpenSheet(el.dataset.id, el);
  else if (action === "member-settings") wsOpenMemberSettings(el.dataset.id, el);
  else if (action === "preview") wsOpenPreview(el.dataset.user, el);
  else if (action === "team-preview") wsOpenTeamPreview(el);
  else if (action === "preview-sheet") {
    document.querySelectorAll("[data-preview-file='" + el.dataset.file + "']").forEach((panel) => { panel.hidden = panel.dataset.previewSheet !== el.dataset.sheet; });
    document.querySelectorAll("[data-action='preview-sheet'][data-file='" + el.dataset.file + "']").forEach((tab) => { tab.setAttribute("aria-selected", String(tab === el)); });
  }
  else if (action === "edit-session") wsOpenEdit(el.dataset.id, el);
  else if (action === "add-session") wsOpenEdit("", el);
  else if (action === "work-gap") wsOpenEdit("", el, { start: el.dataset.start, end: el.dataset.end });
  else if (action === "duty") dutyEditor(el);
  else if (action === "add-day") wsOpenAddDay(el.dataset.user, el);
  else if (action === "remove-session") wsRemoveSession(el);
  else if (action === "settings-delivery") wsOpenSettings(el, "setDelivery");
  else if (action === "settings-desktop") wsOpenSettings(el, "setDesktop");
  else if (action === "reload") wsLoadPage();
  else if (action === "signout") $("signout").click();
});
$("wsMain").addEventListener("change", (event) => {
  const role = event.target.dataset.role;
  if (role === "month") {
    wsShowMonth(event.target.value);
  } else if (role === "scope") { ws.scope = event.target.value; wsSyncUrl(true); wsRender(); }
  else if (role === "sort") { ws.sort = event.target.value; wsSyncUrl(true); wsRender(); }
  else if (role === "range") { const dates = wsRangeDates(); wsSetRange(event.target.value === "custom" ? { preset: "custom", start: dates.start, end: dates.end } : { preset: event.target.value }); }
});
$("wsMain").addEventListener("input", (event) => {
  if (event.target.dataset.role === "search") { ws.query = event.target.value; ws.rosterPage = 0; ws.untrackedPage = 0; ws.expanded.clear(); wsRenderRoster(); }
});
$("wsSettings").onclick = (event) => wsOpenSettings(event.currentTarget);
$("wsAccount").onclick = (event) => wsOpenAccount(event.currentTarget);
$("wsTeam").onchange = () => startWorkspace(ws.me, $("wsTeam").value, true);
async function wsCheckDevice(button) {
  button.disabled = true; button.textContent = "Checking...";
  try { const response = await api("/api/tracking"); if (response.ok) ws.me.tracking = await response.json(); } catch {}
  await wsLoadPage();
  wsRender();
  if (ws.me.tracking && ws.me.tracking.status === "no_device") wsToast("Still no computer connected. Sign in from the clocked icon, then check again.");
}
window.addEventListener("popstate", () => {
  if (!ws.me || $("workspace").classList.contains("hidden")) return;
  // Back closes what is open on top of the page first, and leaves the page where it was.
  if (wsDialogs.length) {
    for (const frame of [...wsDialogs].reverse()) wsCloseDialog(frame.id);
    wsSyncUrl(true);
    return;
  }
  const team = new URLSearchParams(location.search).get("team") || "";
  if (team !== (wsIsTeam() ? orgId : ws.me.work?.teams.length && !orgId ? "@mine" : "")) { startWorkspace(ws.me); return; }
  const period = ws.period, filter = ws.workFilter;
  wsReadUrl();
  if (filter !== ws.workFilter) { $("workFilter").value = ws.workFilter == null ? "*" : ws.workFilter; ws.personal = null; ws.annual = null; ws.annualKey = ""; personalView.clear(true); }
  if (period !== ws.period) { ws.overview = null; ws.attention = false; }
  wsRender(); wsLoadPage();
});
// A tab left open overnight should not show yesterday as today.
document.addEventListener("visibilitychange", () => wsStaleCheck(false));
// A timesheet that stays on screen follows the day too, while nobody is working in it.
setInterval(() => wsStaleCheck(true), 60000);
let wsTouched = 0;
for (const name of ["keydown", "input", "pointerdown"]) document.addEventListener(name, () => { wsTouched = Date.now(); }, true);
function wsStaleCheck(timer) {
  if (document.hidden || !ws.me || wsDialogs.length || $("workspace").classList.contains("hidden") || Date.now() - ws.loadedAt < 300000) return;
  // Stats blanks while it reloads, and a redraw would move the caret or close an open list. A field
  // keeps focus long after it was used, so only recent input counts. A save runs inside a dialog.
  if (timer && (ws.page !== "timesheets" || Date.now() - wsTouched < 60000)) return;
  const period = new URLSearchParams(location.search).get("month") ? ws.period : wsCurrentPeriod();
  if (timer && period !== wsCurrentPeriod()) return;
  ws.period = period;
  wsLoadPage();
}

` + PROJECT_SCRIPT + String.raw`
function wsWorkspaceMemberships(me) {
  const memberships = me.orgs || [];
  const primary = wsPrimaryMembership(memberships);
  return memberships.filter((membership) => membership === primary ||
    (membership.plan !== "single" && isManagerRoleC(membership.role)));
}

/** Show the workspace for this account. Called after sign-in passes the access gates. */
function wsReadUrl() {
  const params = new URLSearchParams(location.search);
  const month = params.get("month"), sort = params.get("sort"), hours = params.get("hours");
  ws.period = month && /^\d{4}-(0[1-9]|1[0-2])$/.test(month) && month <= wsCurrentPeriod() ? month : wsCurrentPeriod();
  ws.page = params.get("view") === "stats" ? "stats" : "timesheets";
  ws.range = wsReadRange(params.get("range") || params.get("year"));
  ws.sort = ["average", "breaks", "name"].includes(sort) ? sort : "worked";
  const person = params.get("person");
  ws.scope = ws.page === "stats" && person ? person : "all";
  ws.expanded = new Set(ws.page === "timesheets" && wsIsTeam() && person ? [person] : []);
  const teams = ws.me.work?.teams || [];
  ws.workFilter = wsIsTeam() || hours === null || !(hours === "personal" || teams.some((t) => t.id === hours)) ? null : hours === "personal" ? "" : hours;
}
async function startWorkspace(me, selectedTeam, push) {
  ++ws.version; ++ws.overviewVersion;
  for (const frame of [...wsDialogs].reverse()) wsCloseDialog(frame.id);
  wsDialogs.length = 0;
  wsInvalidateSettings();
  ws.day = null; ws.edit = null; ws.send = null; ws.sheetId = ""; ws.sheetDay = "";
  ws.settingsMember = ""; ws.messageTarget = ""; ws.busy = false;
  ws.me = me;
  $("managerTracking").hidden = !me.manager;
  wsRefreshTracking(me.tracking).catch(() => {});
  meEmail = (me.user && me.user.email) || "";
  orgId = ""; orgName = ""; orgRole = ""; orgPlanKey = ""; orgCap = 0; memberCount = 0;
  const params = new URLSearchParams(location.search);
  const memberships = wsWorkspaceMemberships(me);
  const storageKey = "clocked:management-team:" + me.user.id;
  let rememberedTeam = "";
  try { rememberedTeam = localStorage.getItem(storageKey) || ""; } catch {}
  const requestedTeam = selectedTeam || params.get("team") || rememberedTeam;
  const membership = requestedTeam === "@mine" && me.work?.teams.length ? null : memberships.find((item) => item.organizationId === requestedTeam) || wsPrimaryMembership(me.orgs || []);
  if (membership) {
    orgId = membership.organizationId; orgName = membership.name || ""; orgRole = membership.role || ""; orgPlanKey = membership.plan || "";
    orgCap = membership.cap || 0; memberCount = membership.memberCount || 1;
    if (isManagerRoleC(orgRole)) {
      ws.mode = orgPlanKey === "single" ? "personal" : "team";
      emailMode = "manager";
    } else {
      ws.mode = "worker"; emailMode = "member";
    }
  } else {
    ws.mode = me.work?.teams.length ? "worker" : "personal"; emailMode = me.work?.teams.length ? "member" : "solo";
  }
  try {
    if (wsIsTeam()) localStorage.setItem(storageKey, orgId); else localStorage.removeItem(storageKey);
  } catch {}
  wsReadUrl();
  if (push) { ws.page = "timesheets"; ws.scope = "all"; ws.expanded.clear(); }
  ws.attention = false;
  ws.weekStates = new Map(); ws.months = new Map(); ws.monthOwner = ""; ws.delivery = null;
  ++ws.annualVersion; ws.annual = null; ws.annualError = ""; ws.annualKey = ""; ws.annualLoading = false;
  ws.query = ""; ws.rosterPage = 0; ws.untrackedPage = 0; ws.overview = null; ws.overviewError = ""; ws.personal = null; ws.personalError = "";
  ws.pending = []; ws.policy = undefined; ws.memberData = null; ws.memberKey = "";
  personalView.clear(true); memberView.clear(true);
  $("wsName").textContent = ws.mode === "personal" ? "Personal account" : orgName || (wsPrimaryMembership(me.orgs || []) || {}).name || "";
  const managed = memberships.filter((item) => isManagerRoleC(item.role) && item.plan !== "single");
  const mine = !!me.work?.teams.length && managed.length > 0;
  if (wsIsTeam()) ws.lastTeam = orgId;
  else if (!managed.some((item) => item.organizationId === ws.lastTeam)) ws.lastTeam = managed.length ? managed[0].organizationId : "";
  const switchable = memberships.length > 1;
  wsShow("wsName", !switchable); wsShow("wsTeamSwitch", switchable);
  $("wsTeam").innerHTML = (orgId ? "" : "<option value='@mine'>My own hours</option>") + memberships.map((item) => "<option value='" + wsEsc(item.organizationId) + "'>" + wsEsc(item.name) + "</option>").join("");
  $("wsTeam").value = orgId || "@mine";
  wsShow("wsGoTeam", mine && !wsIsTeam()); wsShow("wsGoMine", mine && wsIsTeam());
  $("wsHome").textContent = wsIsTeam() ? "Team" : "My timesheet";

  $("wsSettings").setAttribute("aria-label", "Settings");
  $("settingsTeamTab").hidden = !(wsIsTeam() && isManagerRoleC(orgRole));
  wsShow("settingsTeamTab", !$("settingsTeamTab").hidden);
  $("wsAccount").textContent = wsModel.initials(meEmail);
  // The year recap is offered while people are looking back: December and January.
  const now = wsToday(), recapYear = now.m === 12 ? now.y : now.y - 1;
  wsShow("wsYear", (now.m === 12 || now.m === 1) && !!me.tracking && me.tracking.status !== "no_device");
  $("wsYear").textContent = recapYear + " recap";
  $("wsYear").href = "/year?year=" + recapYear;
  // The operator invitation form lives in Settings rather than above the workspace.
  const operatorCard = $("operatorInvites");
  if (operatorCard) {
    if (operatorCard.parentNode !== $("operatorSlot")) $("operatorSlot").appendChild(operatorCard);
    operatorCard.classList.toggle("hidden", !me.operator);
  }
  $("workspace").classList.remove("hidden");
  if (me.work) { showWork(me); loadProjects(); }
  wsSyncUrl(push);
  wsRender();
  wsLoadDelivery();
  if (wsIsTeam()) { wsLoadPending(); wsLoadPolicy(); }
  await wsLoadPage();
}
`;
