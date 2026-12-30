import { scopedRows, type SessionScope } from "./team-scope.js";
import type { Env } from "./types";
import { isManagerRole, type PrimaryMembership } from "./memberships.js";
import { DEFAULT_TIME_POLICY, getTimePolicy, type TimePolicy } from "./time-policy.js";
import { loadProjectTime, type Worked } from "./project-time.js";
import { dutyEnabled } from "./worker-permissions.js";
import { dutyDates, listDuty } from "./tzav8.js";
import { expandCalendarDays } from "./calendar-days.js";
import {
  unionMinutes,
  type TimeInterval,
} from "./session-intervals.js";
import {
  formatDateLabel,
  formatHM,
  isKnownTimeZone,
  localDateString,
  localYMD,
  parseReportPeriod,
  reportBoundsUtc,
  reportDateBounds,
  nextLocalMidnightUtc,
} from "./time.js";

interface ZonedTimeInterval extends TimeInterval {
  startTimezone: string;
  endTimezone: string;
  /** Why recorded presence stopped at `end`, as stored with the session. */
  endCause: BreakCause;
}

/** Recorded clock-out reason that opened a break. "entry" marks time typed into
 * the dashboard, whose end says nothing about why the person stopped. */
export type BreakCause =
  | "idle" | "lock" | "suspend" | "shutdown" | "quit" | "crash" | "manual" | "limit" | "entry" | "unknown";

const RECORDED_CAUSES = new Set(["idle", "lock", "suspend", "shutdown", "quit", "crash", "manual", "limit"]);

function breakCause(row: SessionRow): BreakCause {
  if (row.edited_by != null) return "entry";
  const reason = (row.end_reason ?? "").toLowerCase();
  return RECORDED_CAUSES.has(reason) ? reason as BreakCause : "unknown";
}

interface LocalDayIntervals {
  date: string;
  label: string;
  intervals: ZonedTimeInterval[];
}

/** Gaps shorter than this are lock/unlock, suspend/resume, or app-relaunch
 * blips — not real breaks — so they're omitted from the Breaks column. Worked
 * minutes are the union of session intervals and are unaffected either way. */
const MIN_BREAK_MS = 2 * 60 * 1000;

export interface DayHours {
  date: string; // "YYYY-MM-DD" (local)
  tzav8?: boolean;
  scheduledOff?: boolean;
  label: string; // e.g. "Monday, June 29, 2026"
  minutes: number;
  paidLunchMinutes?: number;
  overtimeMinutes?: number;
}

export interface DayBreak {
  start: string; // "HH:MM" local
  end: string;
  minutes: number;
  cause: BreakCause;
  lunch?: boolean;
  flagged?: boolean;
}

/** A local day with at least one session. Breaks are gaps between the day's
 * merged sessions, so overlapping devices never create or hide a break. */
export interface RecordedDay {
  date: string;
  minutes: number;
  start: string;
  end: string;
  breakMinutes: number;
  breaks: DayBreak[];
  recordedMinutes?: number;
  paidLunchMinutes?: number;
  overtimeMinutes?: number;
  longBreakCount?: number;
  /** Length of a session of 14 hours or more that touches this day and no manager has checked. */
  longSessionMinutes?: number;
}

export interface HoursReport {
  period: string; // YYYY-MM month or YYYY-MM-DD week start or inclusive date range
  tz: string;
  days: DayHours[];
  tzav8?: string[];
  activeDays: number;
  totalMinutes: number;
  paidLunchMinutes?: number;
  overtimeMinutes?: number;
}

/** Clamp sessions to the report period, split at local midnight, and group by day. */
function splitSessions(
  rows: readonly SessionRow[],
  period: string,
  fallbackTz: string,
  ownApprover: boolean,
): { grouped: Map<string, LocalDayIntervals>; sessions: SessionSegment[] } {
  const sessions: SessionSegment[] = [];
  const byDay = new Map<string, LocalDayIntervals>();
  const boundsByZone = new Map<string, { start: Date; end: Date }>();
  for (const row of rows) {
    const tz = validTimezoneOr(row.timezone, fallbackTz);
    const bounds = boundsByZone.get(tz) ?? reportBoundsUtc(period, tz);
    boundsByZone.set(tz, bounds);
    const { start, end } = bounds;
    const rawStart = Date.parse(row.start_utc);
    const rawEnd = Date.parse(row.end_utc);
    if (Number.isNaN(rawStart) || Number.isNaN(rawEnd) || rawEnd <= rawStart) continue;

    let segStart = new Date(Math.max(rawStart, start.getTime()));
    const sessionEnd = new Date(Math.min(rawEnd, end.getTime()));
    while (segStart < sessionEnd) {
      const midnight = nextLocalMidnightUtc(segStart, tz);
      const segEnd = midnight < sessionEnd ? midnight : sessionEnd;
      const date = localDateString(segStart, tz);
      const existing = byDay.get(date);
      const interval = {
        start: segStart.getTime(),
        end: segEnd.getTime(),
        startTimezone: tz,
        endTimezone: tz,
        endCause: breakCause(row),
      };
      if (existing) existing.intervals.push(interval);
      else {
        byDay.set(date, {
          date,
          label: formatDateLabel(segStart, tz),
          intervals: [interval],
        });
      }
      const startTime = formatHM(segStart, tz);
      const endTime = formatHM(segEnd, tz);
      const startMin = minutesFromMidnight(startTime);
      // Where a clock change skips midnight, the day ends at what reads as 01:00.
      const endMin = segEnd.getTime() === midnight.getTime() ? 1440 : minutesFromMidnight(endTime) || 1440;
      sessions.push({
        id: row.id,
        date,
        start: startTime,
        end: endTime,
        minutes: Math.max(0, Math.round((segEnd.getTime() - segStart.getTime()) / 60000)),
        startMs: segStart.getTime(),
        endMs: segEnd.getTime(),
        startMin,
        endMin: Math.max(endMin, startMin + 1),
        start_reason: row.start_reason,
        end_reason: row.end_reason,
        source: row.start_reason === "manual" ? "manual" : "app",
        timezone: tz,
        sessionStartUtc: new Date(rawStart).toISOString(),
        sessionEndUtc: new Date(rawEnd).toISOString(),
        entry: row.edited_by == null ? null : row.replaces_id == null ? "added" : "edited",
        editor: row.edited_by == null ? null : row.edited_by === row.user_id ? "self" : "other",
        checked: row.edited_by != null && (row.edited_by !== row.user_id || ownApprover),
      });
      segStart = segEnd;
    }
  }
  return { grouped: byDay, sessions };
}

/** Include the local report period in every supported timezone, then clamp each row. */
export function periodQueryBounds(period: string): { start: Date; end: Date } {
  const dates = reportDateBounds(period);
  const padding = 15 * 60 * 60 * 1000;
  return {
    start: new Date(Date.parse(dates.start + "T00:00:00Z") - padding),
    end: new Date(Date.parse(dates.end + "T00:00:00Z") + padding),
  };
}

/** Timezone the desktop recorded on local `date` ("YYYY-MM-DD"), i.e. where the
 * user was that work day; `fallback` when no desktop session exists that day. */
export async function timezoneForLocalDate(
  env: Env,
  userId: string,
  date: string,
  fallback: string,
): Promise<string> {
  const [y, m, d] = date.split("-").map(Number);
  const dayStartUtc = Date.UTC(y, m - 1, d);
  const hour = 60 * 60 * 1000;
  const res = await env.DB.prepare(
    `SELECT start_utc, timezone FROM sessions
      WHERE user_id = ? AND timezone IS NOT NULL AND (COALESCE(start_reason, '') != 'manual' OR replaces_id IS NOT NULL)
        AND start_utc >= ? AND start_utc < ?
      ORDER BY start_utc`,
  )
    .bind(
      userId,
      new Date(dayStartUtc - 14 * hour).toISOString(),
      new Date(dayStartUtc + 36 * hour).toISOString(),
    )
    .all<{ start_utc: string; timezone: string }>();
  for (const row of res.results ?? []) {
    const tz = validTimezoneOr(row.timezone, "");
    if (!tz) continue;
    if (localDateString(new Date(row.start_utc), tz) === date) return tz;
  }
  // Nothing recorded that day: the zone their computer last used beats the delivery setting.
  const latest = await env.DB.prepare(
    `SELECT timezone FROM sessions
      WHERE user_id = ? AND timezone IS NOT NULL AND (COALESCE(start_reason, '') != 'manual' OR replaces_id IS NOT NULL)
      ORDER BY start_utc DESC LIMIT 1`,
  ).bind(userId).first<{ timezone: string }>();
  return validTimezoneOr(latest?.timezone, fallback);
}

export function validTimezoneOr(timezone: string | null | undefined, fallback: string): string {
  return timezone && isKnownTimeZone(timezone) ? timezone : fallback;
}

/** One local-day slice of a closed session for the dashboard timeline. */
export interface SessionSegment {
  /** Session row id (same for every midnight-split slice of one session). */
  id: string;
  date: string; // local "YYYY-MM-DD" of this slice
  start: string; // "HH:MM" local
  end: string;
  minutes: number;
  /** Absolute bounds for overlap-safe totals in the dashboard timeline. */
  startMs: number;
  endMs: number;
  /** Minutes from local midnight (for bar layout). */
  startMin: number;
  endMin: number;
  start_reason: string | null;
  end_reason: string | null;
  source: "manual" | "app";
  timezone: string;
  /** Full session bounds, so an edit starts from the stored session rather
   * than from this day's slice. */
  sessionStartUtc: string;
  sessionEndUtc: string;
  /** Dashboard entries only: added as missing time, or replacing a session. */
  entry: "added" | "edited" | null;
  /** Who entered it: the account owner, or someone else (a team manager). */
  editor: "self" | "other" | null;
  /** Saved by someone who may approve these hours, so its length is not questioned again. */
  checked: boolean;
}

/** A single session this long usually means recording got stuck, so someone should check it. */
export const LONG_SESSION_MINUTES = 14 * 60;

/** Full length of a suspiciously long session nobody has checked yet, or 0. */
function longSessionMinutes(session: SessionSegment): number {
  const minutes = Math.round((Date.parse(session.sessionEndUtc) - Date.parse(session.sessionStartUtc)) / 60_000);
  return minutes >= LONG_SESSION_MINUTES && !session.checked ? minutes : 0;
}

export interface SessionRow {
  id: string;
  user_id: string | null;
  start_utc: string;
  end_utc: string;
  start_reason: string | null;
  end_reason: string | null;
  timezone: string | null;
  edited_by: string | null;
  replaces_id: string | null;
}

/** Minutes since midnight (0–1439) for a local "HH:MM". */
function minutesFromMidnight(time: string): number {
  const [hour, minute] = time.split(":").map(Number);
  return hour * 60 + minute;
}

/** Quote a CSV field when it contains a comma, quote, or newline (the date
 * label "Monday, June 29, 2026" always needs it), doubling embedded quotes. */
function csvField(s: string): string {
  return /[",\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
}

/** Format a minute total as "H:MM" (e.g. 150 -> "2:30"). */
export function formatHours(minutes: number): string {
  return `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, "0")}`;
}

/** True for Monday–Friday of the local calendar date "YYYY-MM-DD". */
export function isWorkDay(date: string): boolean {
  const dow = new Date(`${date}T00:00:00Z`).getUTCDay(); // 0 = Sun … 6 = Sat
  return dow >= 1 && dow <= 5;
}

/** Weekdays without recorded time, which the CSV and email list as Vacation. */
export function vacationDates(days: readonly DayHours[]): string[] {
  return days.filter((day) => day.minutes === 0 && !day.tzav8 && !day.scheduledOff && isWorkDay(day.date))
    .map((day) => day.date);
}

/** Monday of the week that contains `date`. */
export function weekStart(date: string): string {
  const day = new Date(date + "T00:00:00Z");
  day.setUTCDate(day.getUTCDate() - (day.getUTCDay() + 6) % 7);
  return day.toISOString().slice(0, 10);
}

/** First clock-in, last clock-out, worked minutes, and between-session breaks
 * (each `"HH:MM-HH:MM"`) for one local day. */
export interface DaySpan {
  in: Date;
  inTimezone: string;
  out: Date;
  outTimezone: string;
  minutes: number;
  breaks: string[];
}

function mergeZonedTimeIntervals(intervals: ZonedTimeInterval[]): ZonedTimeInterval[] {
  const sorted = intervals
    .filter((x) => Number.isFinite(x.start) && Number.isFinite(x.end) && x.end > x.start)
    .sort((a, b) => a.start - b.start || a.end - b.end);
  const merged: ZonedTimeInterval[] = [];
  for (const interval of sorted) {
    const last = merged[merged.length - 1];
    if (!last || interval.start > last.end) {
      merged.push({ ...interval });
    } else if (interval.end > last.end) {
      last.end = interval.end;
      last.endTimezone = interval.endTimezone;
      last.endCause = interval.endCause;
    }
  }
  return merged;
}

function expandRange(seed: DayHours[], period: string): { days: DayHours[]; activeDays: number } {
  const byDate = new Map(seed.map((day) => [day.date, day]));
  const bounds = reportDateBounds(period);
  const start = Date.parse(bounds.start);
  const length = (Date.parse(bounds.end) - start) / 86400000;
  const days = Array.from({ length }, (_, i) => {
    const date = new Date(start + i * 86400000);
    const key = date.toISOString().slice(0, 10);
    return byDate.get(key) ?? { date: key, label: formatDateLabel(date, "UTC"), minutes: 0 };
  });
  return { days, activeDays: days.filter((day) => day.minutes > 0).length };
}

export interface Timesheet extends Awaited<ReturnType<typeof loadProjectTime>> {
  report: HoursReport;
  sessions: SessionSegment[];
  recordedDays: RecordedDay[];
  csv: string;
  /** Worked minutes in the week of `weekOf`, when that was asked for. */
  weekMinutes?: number;
}

export const SESSION_COLUMNS =
  "id, user_id, start_utc, end_utc, start_reason, end_reason, timezone, edited_by, replaces_id";

export interface MonthSummary {
  worked: Worked[];
  report: HoursReport;
  sessions: SessionSegment[];
  recordedDays: RecordedDay[];
  spanByDate: Map<string, DaySpan>;
}

/** Day accounting for one account's closed sessions in a report period. */
export function summarizeMonth(
  rows: readonly SessionRow[],
  period: string,
  timezone: string,
  now: Date = new Date(),
  policy: TimePolicy = DEFAULT_TIME_POLICY,
  /** The account answers to nobody else for these hours: no team, or a manager of it. */
  ownApprover = false,
): MonthSummary {
  // Collapse each local day to the union of its sessions. This preserves real
  // gaps while ensuring overlapping sessions from multiple devices count once.
  const worked: Worked[] = [];
  const spanByDate = new Map<string, DaySpan>();
  const labelByDate = new Map<string, string>();
  const recordedDays: RecordedDay[] = [];
  const { grouped, sessions } = splitSessions(rows, period, timezone, ownApprover);
  for (const { date, label, intervals } of grouped.values()) {
    const merged = mergeZonedTimeIntervals(intervals);
    if (merged.length === 0) continue;
    for (const interval of merged) worked.push({date,...interval});
    const breaks: DayBreak[] = [];
    let breakMs = 0;
    for (let i = 1; i < merged.length; i++) {
      const previous = merged[i - 1];
      const current = merged[i];
      const gap = current.start - previous.end;
      if (gap >= MIN_BREAK_MS) {
        breakMs += gap;
        breaks.push({
          start: formatHM(new Date(previous.end), previous.endTimezone),
          end: formatHM(new Date(current.start), current.startTimezone),
          minutes: Math.round(gap / 60_000),
          cause: previous.endCause,
        });
      }
    }
    const recordedMinutes = unionMinutes(merged);
    const lunch = policy.paidLunchMinutes > 0 ? breaks
      .filter((gap) => gap.minutes >= policy.lunchMinMinutes && gap.minutes <= policy.lunchMaxMinutes)
      .reduce<DayBreak | undefined>((longest, gap) => !longest || gap.minutes > longest.minutes ? gap : longest, undefined) : undefined;
    if (lunch) lunch.lunch = true;
    for (const gap of breaks) {
      if (policy.longBreakMinutes > 0 && gap !== lunch && gap.minutes > policy.longBreakMinutes) gap.flagged = true;
    }
    const paidLunchMinutes = Math.min(policy.paidLunchMinutes, lunch?.minutes ?? 0);
    const span: DaySpan = {
      in: new Date(merged[0].start),
      inTimezone: merged[0].startTimezone,
      out: new Date(merged[merged.length - 1].end),
      outTimezone: merged[merged.length - 1].endTimezone,
      minutes: recordedMinutes + paidLunchMinutes,
      breaks: breaks.map((x) => `${x.start}-${x.end}`),
    };
    spanByDate.set(date, span);
    labelByDate.set(date, label);
    recordedDays.push({
      date,
      minutes: span.minutes,
      start: formatHM(span.in, span.inTimezone),
      end: formatHM(span.out, span.outTimezone),
      breakMinutes: Math.round(breakMs / 60_000),
      breaks,
      ...(policy.longBreakMinutes > 0 ? { longBreakCount: breaks.filter((gap) => gap.flagged).length } : {}),
      ...(policy.paidLunchMinutes > 0 || policy.overtime.mode !== "disabled"
        ? { recordedMinutes, paidLunchMinutes, overtimeMinutes: 0 } : {}),
    });
  }
  recordedDays.sort((a, b) => a.date.localeCompare(b.date));
  for (const day of recordedDays) {
    const longest = Math.max(0, ...sessions.filter((s) => s.date === day.date).map(longSessionMinutes));
    if (longest) day.longSessionMinutes = longest;
  }

  if (policy.overtime.mode !== "disabled") {
    const totals = new Map<string, number>();
    if (policy.overtime.mode === "weekly") {
      const first = reportDateBounds(period).start;
      const monday = weekStart(first);
      if (monday < first) {
        const context = summarizeMonth(rows, monday, timezone, now, { ...policy, overtime: { mode: "disabled" } });
        totals.set(monday, context.recordedDays.filter((day) => day.date < first).reduce((sum, day) => sum + day.minutes, 0));
      }
    }
    for (const day of recordedDays) {
      const key = policy.overtime.mode === "daily" ? day.date : weekStart(day.date);
      const before = totals.get(key) ?? 0;
      const threshold = policy.overtime.thresholdMinutes;
      day.overtimeMinutes = Math.max(0, before + day.minutes - threshold) - Math.max(0, before - threshold);
      totals.set(key, before + day.minutes);
    }
  }

  // Expand to calendar days (past months in full, current month through today)
  // so every gap between logged days is visible for vacation marking.
  const seed = recordedDays.map((day) => ({
    date: day.date,
    label: labelByDate.get(day.date) ?? "",
    minutes: day.minutes,
    ...(day.paidLunchMinutes !== undefined ? { paidLunchMinutes: day.paidLunchMinutes, overtimeMinutes: day.overtimeMinutes } : {}),
  }));
  const expanded = parseReportPeriod(period).kind !== "month" ? expandRange(seed, period) : expandCalendarDays(
    seed.sort((a, b) => a.date.localeCompare(b.date)), period, localYMD(now, timezone),
  );
  // Monthly totals include recorded days even when calendar expansion hides them.
  const report: HoursReport = {
    period,
    tz: timezone,
    days: expanded.days,
    activeDays: expanded.activeDays,
    totalMinutes: seed.reduce((sum, day) => sum + day.minutes, 0),
    ...(policy.paidLunchMinutes > 0 || policy.overtime.mode !== "disabled" ? {
      paidLunchMinutes: recordedDays.reduce((sum, day) => sum + (day.paidLunchMinutes ?? 0), 0),
      overtimeMinutes: recordedDays.reduce((sum, day) => sum + (day.overtimeMinutes ?? 0), 0),
    } : {}),
  };
  return { report, sessions, recordedDays, spanByDate, worked };
}

async function approvesOwnHours(env: Env, userId: string, organizationId: string | undefined, rows: readonly SessionRow[]): Promise<boolean> {
  if (!rows.some((row) => row.edited_by === userId)) return false;
  const memberships = await env.DB.prepare("SELECT organizationId, role FROM member WHERE userId = ?")
    .bind(userId).all<{ organizationId: string; role: string }>();
  const relevant = memberships.results.filter((member) => !organizationId || member.organizationId === organizationId);
  return relevant.every((member) => isManagerRole(member.role));
}

/** Load one account's month once; all presentations share the same day accounting. */
export async function buildTimesheet({
  env,
  period,
  userId,
  timezone = env.REPORT_TZ,
  includeProjects = true,
  now = new Date(),
  scope,
  organizationId,
  weekOf,
  membership,
  policy: teamPolicy,
  dutyOn,
}: {
  env: Env;
  period: string;
  userId: string;
  timezone?: string;
  includeProjects?: boolean;
  now?: Date;
  scope: SessionScope;
  organizationId?: string;
  /** A Monday whose week is totalled from the same query. It may reach outside the period. */
  weekOf?: string;
  /** The primary membership when the caller has it: null for none, undefined to look it up. */
  membership?: PrimaryMembership | null;
  policy?: TimePolicy;
  dutyOn?: boolean;
}): Promise<Timesheet> {
  if (scope.kind === "team") organizationId ??= scope.organizationId ?? undefined;
  const policy = teamPolicy ?? (organizationId ? await getTimePolicy(env, organizationId) : DEFAULT_TIME_POLICY);
  const { start, end } = periodQueryBounds(period);
  const week = weekOf ? periodQueryBounds(weekOf) : { start, end };
  const queryStart = new Date(Math.min(start.getTime(), week.start.getTime()));
  const queryEnd = new Date(Math.max(end.getTime(), week.end.getTime()));
  if (policy.overtime.mode === "weekly") {
    start.setUTCDate(start.getUTCDate() - 6);
    queryStart.setUTCDate(queryStart.getUTCDate() - 6);
  }

  const res = await env.DB.prepare(
    `SELECT ${SESSION_COLUMNS} FROM sessions
      WHERE user_id = ? AND end_utc IS NOT NULL AND end_utc > ? AND start_utc < ?
      ORDER BY start_utc`,
  )
    .bind(userId, queryStart.toISOString(), queryEnd.toISOString())
    .all<SessionRow>();
  // Project history depends on which rows it is given, so the wider week never reaches it.
  const from = start.toISOString(), to = end.toISOString();
  const rows = res.results.filter((row) => row.end_utc > from && row.start_utc < to);

  const { report, sessions, recordedDays, spanByDate, worked } =
    summarizeMonth(scopedRows(rows, scope), period, timezone, now, policy, await approvesOwnHours(env, userId, organizationId, rows));
  const weekMinutes = weekOf ? summarizeMonth(scopedRows(res.results, scope), weekOf, timezone, now, policy).report.totalMinutes : undefined;
  if (scope.kind === "team") {
    const date = localDateString(new Date(scope.since), timezone);
    report.days = report.days.filter((day) => day.date >= date);
  }
  const enabled = dutyOn ?? await dutyEnabled(env, userId, organizationId, membership);
  const ranges = enabled ? await listDuty(env, userId, organizationId, membership) : [];
  const duty = dutyDates(report.days, ranges);
  if (duty.length) report.tzav8 = duty;
  for (const day of report.days) {
    if (duty.includes(day.date)) day.tzav8 = true;
    else if (ranges.some(r => r.start <= day.date && day.date <= r.end)) day.scheduledOff = true;
  }
  const { projects, projectSpans } = includeProjects
    ? await loadProjectTime(env,userId,organizationId,scope.kind === "personal" && !organizationId,worked,report.totalMinutes - (report.paidLunchMinutes ?? 0),rows)
    : {projects:[],projectSpans:[]};
  return { report, sessions, recordedDays, projects, projectSpans, csv: renderCsv(report.days, spanByDate, projects, policy, duty),
    ...(weekMinutes === undefined ? {} : { weekMinutes }) };
}

function renderCsv(
  calendarDays: DayHours[],
  spanByDate: Map<string, DaySpan>,
  projects: Timesheet["projects"],
  policy: TimePolicy,
  duty: string[],
): string {
  if (spanByDate.size === 0 && !duty.length) return "";

  const breakdown = policy.paidLunchMinutes > 0 || policy.overtime.mode !== "disabled";
  const lines = ["Date,Clock In,Clock Out,Breaks,Hours Worked" + (breakdown ? ",Paid Lunch,Regular Hours,Overtime" : "") + (duty.length ? ",Tzav 8 days" : "")];
  let totalMinutes = 0;
  let totalLunch = 0;
  let totalOvertime = 0;
  for (const day of calendarDays) {
    const onDuty = day.tzav8;
    const marker = duty.length ? (onDuty ? ",1" : ",") : "";
    const span = spanByDate.get(day.date);
    if (span) {
      lines.push(
        `${csvField(day.label)},${formatHM(span.in, span.inTimezone)},${formatHM(span.out, span.outTimezone)},${csvField(span.breaks.join("; "))},${formatHours(span.minutes)}` +
          (breakdown ? `,${formatHours(day.paidLunchMinutes ?? 0)},${formatHours(day.minutes - (day.overtimeMinutes ?? 0))},${formatHours(day.overtimeMinutes ?? 0)}` : "") + marker,
      );
      totalMinutes += span.minutes;
      totalLunch += day.paidLunchMinutes ?? 0;
      totalOvertime += day.overtimeMinutes ?? 0;
    } else if (onDuty || (!day.scheduledOff && isWorkDay(day.date))) {
      lines.push(`${csvField(day.label)},${onDuty ? "Tzav 8" : "Vacation"},,,` + (breakdown ? ",,," : "") + marker);
    }
  }

  lines.push((breakdown ? ",,,,,,," : ",,,,") + (duty.length ? "," : ""));
  lines.push(`,,,Total,${formatHours(totalMinutes)}` + (breakdown ? `,${formatHours(totalLunch)},${formatHours(totalMinutes - totalOvertime)},${formatHours(totalOvertime)}` : "") + (duty.length ? "," + duty.length : ""));

  // Policy credits are excluded from recorded project time.
  if (projects.length > 0) {
    lines.push("");
    lines.push("Project,Hours");
    for (const p of projects) {
      lines.push(`${csvField(/^[=+@-]/.test(p.name) ? "'" + p.name : p.name)},${formatHours(p.minutes)}`);
    }
  }

  return lines.join("\n") + "\n";
}
