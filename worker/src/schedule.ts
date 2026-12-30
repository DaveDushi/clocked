import { isKnownTimeZone, localYMD, tzOffsetMs, wallToUtc } from "./time.js";
import { createWorkspaceModel } from "./workspace-model.js";

const calendar = createWorkspaceModel();

function deliveryDate(now: Date, timezone: string) {
  const { y, m, d } = localYMD(now, timezone);
  return new Date(Date.UTC(y, m - 1, d)).toISOString().slice(0, 10);
}

/** Defaults preserve the original once-daily 06:00 UTC report trigger. */
export const DEFAULT_SEND_TIME = "06:00";
export const DEFAULT_SEND_TIMEZONE = "UTC";
export const SEND_DAY_LAST = 99;

export interface SendSchedule {
  /** Omitted for legacy monthly schedules. Weekly days are ISO weekdays 1..7. */
  frequency?: "monthly" | "weekly" | "biweekly" | "semimonthly";
  startDate?: string;
  /** 0 disables automatic delivery; 99 means the last day of the month. */
  day: number;
  /** 24-hour wall-clock time in HH:MM form. */
  time: string;
  /** IANA timezone name (UTC is also accepted). */
  timezone: string;
}

export function isValidSendDay(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isInteger(value) &&
    (value === 0 || value === SEND_DAY_LAST || (value >= 1 && value <= 28))
  );
}

export function isValidSendTime(value: unknown): value is string {
  return typeof value === "string" && /^(?:[01]\d|2[0-3]):[0-5]\d$/.test(value);
}

export function isValidTimeZone(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= 100 && isKnownTimeZone(value);
}

/**
 * True only for the one cron minute represented by `now` in the schedule timezone.
 * A send time that exists goes out at that time. A time a clock change skips goes out once,
 * an hour later west of UTC and an hour earlier east of it. A repeated time goes out once,
 * at its first occurrence.
 */
export function isScheduleDue(schedule: SendSchedule, now: Date): boolean {
  if (schedule.day === 0) return false;
  const date = deliveryDate(now, schedule.timezone);
  if (!calendar.matchesDelivery(date, schedule)) return false;
  const [y, m, d] = date.split("-").map(Number);
  const [hour, minute] = schedule.time.split(":").map(Number);
  const wall = Date.UTC(y, m - 1, d, hour, minute);
  const reads = (t: Date) => t.getTime() + tzOffsetMs(t, schedule.timezone) === wall;
  let due = wallToUtc(y, m, d, hour, minute, 0, schedule.timezone);
  // Beside a clock change a time near midnight can land on the neighbouring date, where this schedule
  // is not due, so the report would never go out. Later in the day the first answer can be on the
  // right date but an hour off. In both cases the offset found there gives the time meant.
  const other = new Date(wall - tzOffsetMs(due, schedule.timezone));
  if (deliveryDate(due, schedule.timezone) !== date || (!reads(due) && reads(other))) due = other;
  return Math.floor(due.getTime() / 60_000) === Math.floor(now.getTime() / 60_000);
}

/** Preserve existing month and week keys for sent-report deduplication. */
export function periodForSchedule(schedule: SendSchedule, now: Date): string {
  const { start, end } = calendar.deliveryRange(deliveryDate(now, schedule.timezone), schedule.frequency);
  if (schedule.frequency === "weekly") return start;
  if (schedule.frequency === "biweekly" || schedule.frequency === "semimonthly") return start + "_to_" + end;
  return start.slice(0, 7);
}
