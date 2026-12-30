import { resolveProjectTime, type Switch, type Override, type Metadata } from "./project-time.js";
import { teamDutyEnabled } from "./worker-permissions.js";
import type { DutyDocument } from "./tzav8-documents.js";
import { dutyDates, type DutyRange } from "./tzav8.js";
import { trackingStatus, type TrackingStatus } from "./tracking.js";
import { workScope, scopedRows, type Change, type SessionScope } from "./team-scope.js";
import { breakStats, teamBreakStats, type BreakStats } from "./break-stats.js";
import { getTeamDelivery } from "./delivery.js";
import { isManagerRole } from "./memberships.js";
import { buildAndSendTeamReport } from "./email.js";
import {
  periodQueryBounds,
  SESSION_COLUMNS,
  summarizeMonth,
  vacationDates,
  weekStart,
  type SessionRow,
} from "./report.js";
import { readSent } from "./sent-log.js";
import { localYMD } from "./time.js";
import type { Env } from "./types";
import { getTimePolicy, type TimePolicy } from "./time-policy.js";

export interface OverviewDay {
  date: string;
  minutes: number;
  start: string;
  end: string;
  breakMinutes: number;
  breakCount: number;
  paidLunchMinutes?: number;
  overtimeMinutes?: number;
  longBreakCount?: number;
  /** Length of a session of 14 hours or more that touches this day and nobody has checked. */
  longSessionMinutes?: number;
}

export interface OverviewMember {
  projects?: ReturnType<typeof resolveProjectTime>["projects"];
  id: string;
  name: string;
  email: string;
  role: string;
  tracking?: TrackingStatus;
  stats: BreakStats;
  days: OverviewDay[];
  tzav8?: string[];
  documents?: DutyDocument[];
  /** Sessions entered or edited in the dashboard this month. */
  enteredSessions: number;
  /** First local date that belongs to this team; "" when there is no lower bound. */
  since: string;
  /** Latest local date a device recorded for this team, in any month. Time added by hand does not count. */
  lastRecorded: string | null;
  /** Worked minutes this week. Only while the current month is selected. */
  weekMinutes?: number;
  /** Weekdays the report lists as Vacation. */
  vacation: string[];
}

export interface TeamOverview {
  period: string;
  overtimeMode: TimePolicy["overtime"]["mode"];
  tz: string;
  /** Local date of "today" in the team timezone; the month is partial while it is inside it. */
  today: string;
  members: OverviewMember[];
  /** Member id to the last time their timesheet for this period was emailed. */
  sent: Record<string, string>;
  team: BreakStats;
  median: ReturnType<typeof teamBreakStats>["median"];
}

/** Every member's month in one query, using the same day accounting as a single timesheet. */
export async function buildTeamOverview(
  env: Env,
  organizationId: string,
  period: string,
  timezone: string,
  now: Date = new Date(),
): Promise<TeamOverview> {
  const policy = await getTimePolicy(env, organizationId);
  const members = await env.DB.prepare(
    `SELECT u.id AS id, u.name AS name, u.email AS email, m.role AS role, m.createdAt, o.metadata, (SELECT COUNT(*) FROM api_token t WHERE t.userId = u.id AND EXISTS (SELECT 1 FROM settings WHERE key = 'device:' || t.id || ':connected')) AS devices, (SELECT value FROM settings WHERE key = 'user:' || u.id || ':tracking') AS tracking_preference
       FROM member m JOIN user u ON u.id = m.userId JOIN organization o ON o.id = m.organizationId
      WHERE m.organizationId = ?
      ORDER BY u.name, u.email`,
  ).bind(organizationId).all<{ id: string; name: string; email: string; role: string; createdAt: string | number; metadata: string | null; devices: number; tracking_preference: string | null }>();
  const { start, end } = periodQueryBounds(period);
  const today = dateString(now, timezone);
  const week = today.startsWith(period) ? weekStart(today) : "";
  if (week) start.setTime(Math.min(start.getTime(), periodQueryBounds(week).start.getTime()));
  if (policy.overtime.mode === "weekly") start.setUTCDate(start.getUTCDate() - 6);
  const sessions = await env.DB.prepare(
    `SELECT ${SESSION_COLUMNS.split(", ").map((column) => "s." + column).join(", ")}
       FROM sessions s JOIN member m ON m.userId = s.user_id AND m.organizationId = ?
      WHERE s.end_utc IS NOT NULL AND s.end_utc > ? AND s.start_utc < ?
      ORDER BY s.start_utc`,
  ).bind(organizationId, start.toISOString(), end.toISOString()).all<SessionRow>();
  const ranges = await teamDutyEnabled(env, organizationId) ? await env.DB.prepare(
    `SELECT t.* FROM tzav8 t JOIN member m ON m.userId = t.user_id AND m.id = t.membership_id
      WHERE m.organizationId = ? AND t.end >= ? AND t.start <= ?`,
  ).bind(organizationId, start.toISOString().slice(0, 10), end.toISOString().slice(0, 10))
    .all<DutyRange & { user_id: string }>() : { results: [] };
  const documents = ranges.results.length ? (await env.DB.prepare(
    `SELECT d.id, d.user_id, d.start, d.end, d.kind, d.filename, d.mime, d.size
       FROM tzav8_document d JOIN member m ON m.id = d.membership_id AND m.userId = d.user_id
       WHERE m.organizationId = ? AND d.end >= ? AND d.start <= ?`,
  ).bind(organizationId, start.toISOString().slice(0, 10), end.toISOString().slice(0, 10))
    .all<DutyDocument & { user_id: string }>()).results : [];
  const changes = await env.DB.prepare(
    "SELECT c.* FROM work_change c JOIN member m ON m.userId=c.user_id WHERE m.organizationId=? ORDER BY c.at_ms"
  ).bind(organizationId).all<Change & {user_id:string}>();
  const byUser = new Map<string, Change[]>();
  for (const change of changes.results) {
    const list = byUser.get(change.user_id) ?? [];
    list.push(change);
    byUser.set(change.user_id,list);
  }
  const scopes = new Map(members.results.map(member =>
    [member.id, workScope(byUser.get(member.id) ?? [], organizationId)] as const));
  const rowsByUser = new Map<string, SessionRow[]>();
  for (const row of sessions.results ?? []) {
    if (!row.user_id) continue;
    const scope = scopes.get(row.user_id);
    if (!scope) continue;
    const rows = rowsByUser.get(row.user_id) ?? [];
    rows.push(...scopedRows([row], scope));
    rowsByUser.set(row.user_id, rows);
  }

  // Fetch the roster in bulk, including the last switch preceding the period.
  const labels = await env.DB.prepare("SELECT id,name,color FROM projects WHERE organization_id=?")
    .bind(organizationId).all<Metadata & {id:string}>();
  const metadata = new Map(labels.results.map(p => [p.id,p]));
  const switches = metadata.size ? (await env.DB.prepare(
    "SELECT * FROM project_change WHERE organization_id=? AND at_ms<? AND (at_ms>=? OR id IN (SELECT id FROM (SELECT id,row_number() OVER (PARTITION BY user_id ORDER BY at_ms DESC,coalesce(order_ms,at_ms) DESC,created_at DESC,id DESC) AS n FROM project_change WHERE organization_id=? AND at_ms<?) WHERE n=1))"
  ).bind(organizationId,end.getTime(),start.getTime(),organizationId,start.getTime()).all<Switch & {user_id:string}>()).results : [];
  const overrides = metadata.size ? (await env.DB.prepare(
    "SELECT * FROM project_override WHERE organization_id=? AND end_ms>? AND start_ms<?"
  ).bind(organizationId,start.getTime(),end.getTime()).all<Override & {user_id:string}>()).results : [];
  const latest = await lastRecordedDates(env, organizationId, scopes, timezone);
  const overview = (members.results ?? []).map((member): OverviewMember => {
    const month = summarizeMonth(rowsByUser.get(member.id) ?? [], period, timezone, now, policy, isManagerRole(member.role));
    const scope = scopes.get(member.id);
    const since = scope?.kind === "team" ? dateString(new Date(scope.since), timezone) : "";
    const own = month.report.days.filter(day => day.date >= since);
    const duty = ranges.results.filter(range => range.user_id === member.id);
    const tzav8 = dutyDates(own, duty);
    // A member with neither sessions nor duty has no CSV, so nothing is listed as Vacation.
    const reported = month.recordedDays.length > 0 || tzav8.length > 0;
    return {
      ...(tzav8.length ? { tzav8, documents: documents.filter(d => d.user_id === member.id && tzav8.some(date => d.start <= date && date <= d.end)) } : {}),
      id: member.id, email: member.email, role: member.role,
      name: member.name || member.email,
      tracking: trackingStatus(member.tracking_preference !== "off", member.devices > 0),
      stats: breakStats(month.recordedDays),
      ...(metadata.size ? {projects:resolveProjectTime(month.worked,switches.filter(c => c.user_id===member.id),
        overrides.filter(o => o.user_id===member.id),metadata,month.report.totalMinutes-(month.report.paidLunchMinutes ?? 0)).projects} : {}),
      days: month.recordedDays.map((day) => ({
        date: day.date, minutes: day.minutes, start: day.start, end: day.end,
        breakMinutes: day.breakMinutes, breakCount: day.breaks.length,
        ...(day.paidLunchMinutes !== undefined ? { paidLunchMinutes: day.paidLunchMinutes, overtimeMinutes: day.overtimeMinutes } : {}),
        ...(day.longBreakCount !== undefined ? { longBreakCount: day.longBreakCount } : {}),
        ...(day.longSessionMinutes ? { longSessionMinutes: day.longSessionMinutes } : {}),
      })),
      since,
      lastRecorded: latest.get(member.id) ?? null,
      ...(week ? { weekMinutes: summarizeMonth(rowsByUser.get(member.id) ?? [], week, timezone, now, policy).report.totalMinutes } : {}),
      vacation: reported ? vacationDates(own.filter(day =>
        !tzav8.includes(day.date) && !duty.some(range => range.start <= day.date && day.date <= range.end))) : [],
      enteredSessions: new Set(month.sessions.filter((s) => s.entry !== null).map((s) => s.id)).size,
    };
  });
  const { team, median } = teamBreakStats(overview.map((member) => member.stats));
  return {
    period,
    overtimeMode: policy.overtime.mode,
    tz: timezone,
    today,
    members: overview,
    sent: await readSent(env, { kind: "team", id: organizationId }, period),
    team,
    median,
  };
}

function dateString(at: Date, timezone: string): string {
  const { y, m, d } = localYMD(at, timezone);
  return `${y}-${String(m).padStart(2, "0")}-${String(d).padStart(2, "0")}`;
}

/** Latest day a device recorded for each member of this team. Time for another team never counts. */
async function lastRecordedDates(
  env: Env, organizationId: string, scopes: Map<string, SessionScope>, timezone: string,
): Promise<Map<string, string>> {
  const latest = await env.DB.prepare(
    `SELECT s.user_id, s.start_utc, MAX(s.end_utc) AS end_utc
       FROM sessions s JOIN member m ON m.userId = s.user_id AND m.organizationId = ?
      WHERE s.end_utc IS NOT NULL AND (s.edited_by IS NULL OR s.replaces_id IS NOT NULL) GROUP BY s.user_id`,
  ).bind(organizationId).all<{ user_id: string; start_utc: string; end_utc: string }>();
  const dates = new Map<string, string>();
  for (const row of latest.results) {
    const scope = scopes.get(row.user_id);
    if (!scope) continue;
    let own = scopedRows([row], scope);
    // Someone now recording for another team: look inside this team's own windows instead.
    const windows = scope.kind === "team" && scope.windows ? [...scope.windows].reverse() : [];
    for (const window of own.length ? [] : windows) {
      const to = window.to === Infinity ? "9999" : new Date(window.to).toISOString();
      const inside = await env.DB.prepare(
        `SELECT user_id, start_utc, end_utc FROM sessions
          WHERE user_id = ? AND end_utc IS NOT NULL AND (edited_by IS NULL OR replaces_id IS NOT NULL)
            AND end_utc > ? AND start_utc < ? ORDER BY end_utc DESC LIMIT 1`,
      ).bind(row.user_id, new Date(window.from).toISOString(), to).first<{ user_id: string; start_utc: string; end_utc: string }>();
      own = inside ? scopedRows([inside], scope) : [];
      if (own.length) break;
    }
    const last = own.at(-1);
    if (last) dates.set(row.user_id, dateString(new Date(Date.parse(last.end_utc) - 1), timezone));
  }
  return dates;
}

export const MAX_TEAM_SEND = 100;

export type TeamSendResult =
  | { ok: true; period: string; recipients: string[]; results: { userId: string; ok: boolean; error?: string }[] }
  | { ok: false; status: number; error: string };

/** Parse and validate a bulk selection: unique member ids, at least one. */
export function parseSelection(value: unknown): string[] | null {
  if (!Array.isArray(value)) return null;
  const ids = [...new Set(value.filter((id): id is string => typeof id === "string" && id.length > 0 && id.length <= 128))];
  if (ids.length === 0 || ids.length !== value.length || ids.length > MAX_TEAM_SEND) return null;
  return ids;
}

/**
 * Email the selected timesheets together to the team's delivery recipients.
 * Callers authorize the manager; this rejects the whole request if any selected
 * id is not a current member, so nobody outside the team can be included.
 */
export async function sendTeamTimesheets(
  env: Env,
  organizationId: string,
  period: string,
  userIds: readonly string[],
): Promise<TeamSendResult> {
  const members = await env.DB.prepare("SELECT userId FROM member WHERE organizationId = ?")
    .bind(organizationId).all<{ userId: string }>();
  const ids = new Set((members.results ?? []).map((member) => member.userId));
  if (!userIds.every((id) => ids.has(id))) {
    return { ok: false, status: 403, error: "selection includes someone outside your team" };
  }
  const delivery = await getTeamDelivery(env, organizationId);
  const recipients = delivery.recipients.length ? delivery.recipients : delivery.defaultRecipients;
  if (recipients.length === 0) return { ok: false, status: 400, error: "no recipients" };
  const sent = await buildAndSendTeamReport(env, period, {
    force: true, userIds, to: recipients, timezone: delivery.schedule.timezone, organizationId,
  });
  const results = userIds.map((userId) => sent.ok
    ? { userId, ok: true } : { userId, ok: false, error: sent.error || "send failed" });
  return { ok: true, period, recipients, results };
}
