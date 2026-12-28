import { mergeTimeIntervals, type TimeInterval } from "./session-intervals.js";
import { localYMD } from "./time.js";
import { periodQueryBounds, SESSION_COLUMNS, summarizeMonth, type RecordedDay, type SessionRow, type SessionSegment } from "./report.js";
import type { Env } from "./types";

/** Fewer recorded days than this say little about a year, so there is no recap. */
export const MIN_RECAP_DAYS = 5;
/** Shorter gaps are usually just a weekend. */
const MIN_TIME_OFF_DAYS = 4;
const DAY_MS = 86_400_000;

export type RecapStyle = "night" | "early" | "sprinter" | "diver" | "metronome" | "free";

export interface YearRecap {
  ready: true;
  year: number;
  /** Last local date covered while the year is still running, else null. */
  through: string | null;
  totalMinutes: number;
  activeDays: number;
  /** Every local date with recorded time, in order. */
  activeDates: string[];
  /** January first. */
  months: number[];
  /** Sunday first. */
  weekdays: number[];
  /** Recorded minutes in each local hour, midnight first. */
  hours: number[];
  /** Median first clock-in and last clock-out, in minutes from midnight. */
  typicalStart: number;
  typicalEnd: number;
  longestDay: { date: string; minutes: number; startMin: number; endMin: number };
  breaks: { count: number; minutes: number };
  timeOff: { start: string; end: string; days: number } | null;
  style: RecapStyle;
}

export type YearRecapResult = YearRecap | { ready: false; year: number; activeDays: number };

function isoDate({ y, m, d }: { y: number; m: number; d: number }): string {
  return `${y}-${String(m).padStart(2, "0")}-${String(d).padStart(2, "0")}`;
}

function addDays(date: string, days: number): string {
  return new Date(Date.parse(date + "T00:00:00Z") + days * DAY_MS).toISOString().slice(0, 10);
}

function clockMinutes(time: string): number {
  const [h, m] = time.split(":").map(Number);
  return h * 60 + m;
}

function quantile(values: readonly number[], q: number): number {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.round((sorted.length - 1) * q)];
}

function indexOfMax(values: readonly number[]): number {
  return values.indexOf(Math.max(...values));
}

/** The year people look back on: the current one in December, otherwise the last full one. */
export function defaultRecapYear(now: Date, timezone: string): number {
  const { y, m } = localYMD(now, timezone);
  return m === 12 ? y : y - 1;
}

/** Longest run of days without recorded time between two recorded days. A run that
 * touches reserve duty is skipped, because that was not time off. */
function longestTimeOff(days: readonly RecordedDay[], duty: readonly { start: string; end: string }[]): YearRecap["timeOff"] {
  let best: YearRecap["timeOff"] = null;
  for (let i = 1; i < days.length; i++) {
    const start = addDays(days[i - 1].date, 1);
    const end = addDays(days[i].date, -1);
    const length = (Date.parse(end) - Date.parse(start)) / DAY_MS + 1;
    if (length < MIN_TIME_OFF_DAYS || (best && length <= best.days)) continue;
    if (duty.some((range) => range.start <= end && range.end >= start)) continue;
    best = { start, end, days: length };
  }
  return best;
}

function pickStyle(hours: readonly number[], breaksPerDay: number, starts: readonly number[]): RecapStyle {
  const total = hours.reduce((sum, minutes) => sum + minutes, 0);
  const share = (from: number, to: number) =>
    hours.slice(from, to).reduce((sum, minutes) => sum + minutes, 0) / total;
  if (share(21, 24) + share(0, 5) >= 0.2) return "night";
  if (share(5, 9) >= 0.2) return "early";
  if (breaksPerDay >= 6) return "sprinter";
  if (breaksPerDay <= 1.5) return "diver";
  if (quantile(starts, 0.75) - quantile(starts, 0.25) <= 45) return "metronome";
  return "free";
}

export function summarizeYear({ rows, duty, year, timezone, now }: {
  rows: readonly SessionRow[];
  duty: readonly { start: string; end: string }[];
  year: number;
  timezone: string;
  now: Date;
}): YearRecapResult {
  const months: number[] = [];
  const days: RecordedDay[] = [];
  const byDate = new Map<string, SessionSegment[]>();
  for (let month = 1; month <= 12; month++) {
    const period = `${year}-${String(month).padStart(2, "0")}`;
    const bounds = periodQueryBounds(period);
    const start = bounds.start.toISOString(), end = bounds.end.toISOString();
    // The timesheet's own accounting, so the recap agrees with the monthly totals.
    const summary = summarizeMonth(rows.filter((row) => row.end_utc > start && row.start_utc < end), period, timezone, now);
    months.push(summary.report.totalMinutes);
    days.push(...summary.recordedDays);
    for (const segment of summary.sessions) {
      const existing = byDate.get(segment.date);
      if (existing) existing.push(segment); else byDate.set(segment.date, [segment]);
    }
  }
  if (days.length < MIN_RECAP_DAYS) return { ready: false, year, activeDays: days.length };

  const weekdays = Array<number>(7).fill(0);
  for (const day of days) weekdays[new Date(day.date + "T00:00:00Z").getUTCDay()] += day.minutes;

  const hours = Array<number>(24).fill(0);
  for (const segments of byDate.values()) {
    const merged: TimeInterval[] = mergeTimeIntervals(segments.map((s) => ({ start: s.startMin, end: s.endMin })));
    for (const { start, end } of merged) {
      for (let hour = Math.floor(start / 60); hour * 60 < end; hour++) {
        hours[hour] += Math.min(end, (hour + 1) * 60) - Math.max(start, hour * 60);
      }
    }
  }

  // A day that starts or ends exactly at midnight is a session split between two dates.
  const startTimes = days.map((day) => clockMinutes(day.start));
  const endTimes = days.map((day) => clockMinutes(day.end));
  const starts = startTimes.some((time) => time > 0) ? startTimes.filter((time) => time > 0) : startTimes;
  const ends = endTimes.some((time) => time > 0) ? endTimes.filter((time) => time > 0) : endTimes;

  const longest = days[indexOfMax(days.map((day) => day.minutes))];
  const breaks = {
    count: days.reduce((sum, day) => sum + day.breaks.length, 0),
    minutes: days.reduce((sum, day) => sum + day.breakMinutes, 0),
  };
  const today = localYMD(now, timezone);
  return {
    ready: true,
    year,
    through: today.y === year ? isoDate(today) : null,
    totalMinutes: months.reduce((sum, minutes) => sum + minutes, 0),
    activeDays: days.length,
    activeDates: days.map((day) => day.date),
    months,
    weekdays,
    hours,
    typicalStart: quantile(starts, 0.5),
    typicalEnd: quantile(ends, 0.5),
    longestDay: {
      date: longest.date, minutes: longest.minutes,
      startMin: clockMinutes(longest.start), endMin: clockMinutes(longest.end) || 1440,
    },
    breaks,
    timeOff: longestTimeOff(days, duty),
    style: pickStyle(hours, breaks.count / days.length, starts),
  };
}

/** One account's own year, across every team it recorded time for. */
export async function buildYearRecap(env: Env, userId: string, year: number, timezone: string, now = new Date()): Promise<YearRecapResult> {
  const start = periodQueryBounds(`${year}-01`).start.toISOString();
  const end = periodQueryBounds(`${year}-12`).end.toISOString();
  const [sessions, duty] = await Promise.all([
    env.DB.prepare(`SELECT ${SESSION_COLUMNS} FROM sessions
      WHERE user_id = ? AND end_utc IS NOT NULL AND end_utc > ? AND start_utc < ? ORDER BY start_utc`)
      .bind(userId, start, end).all<SessionRow>(),
    env.DB.prepare("SELECT start, end FROM tzav8 WHERE user_id = ?")
      .bind(userId).all<{ start: string; end: string }>(),
  ]);
  return summarizeYear({
    rows: sessions.results,
    duty: duty.results,
    year, timezone, now,
  });
}

export async function handleYearRecap(url: URL, env: Env, userId: string, timezone: string, now = new Date()): Promise<Response> {
  const raw = url.searchParams.get("year");
  const year = raw === null ? defaultRecapYear(now, timezone) : Number(raw);
  if (!Number.isInteger(year) || year < 2000 || year > localYMD(now, timezone).y) {
    return Response.json({ error: "invalid year" }, { status: 400 });
  }
  return Response.json(await buildYearRecap(env, userId, year, timezone, now), { headers: { "cache-control": "no-store" } });
}
