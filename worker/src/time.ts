//! Timezone helpers built only on `Intl` (no external date library).
//! All conversions use the report timezone (IANA name in REPORT_TZ).

const FORMATS = {
  offset: {
    hourCycle: "h23",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  },
  ymd: { year: "numeric", month: "2-digit", day: "2-digit" },
  label: { weekday: "long", month: "long", day: "numeric", year: "numeric" },
  hm: { hourCycle: "h23", hour: "2-digit", minute: "2-digit" },
} satisfies Record<string, Intl.DateTimeFormatOptions>;

// Building a formatter costs far more than using one, and a report needs about
// ten per session. Zone names come from stored client data, so the map is capped.
const MAX_FORMATTERS = 500;
const formatters = new Map<string, Intl.DateTimeFormat>();

/** Throws a RangeError for an unknown zone, every time. */
function formatter(kind: keyof typeof FORMATS, tz: string): Intl.DateTimeFormat {
  const key = kind + "|" + tz;
  const cached = formatters.get(key);
  if (cached) return cached;
  const built = new Intl.DateTimeFormat("en-US", { ...FORMATS[kind], timeZone: tz });
  if (formatters.size >= MAX_FORMATTERS) formatters.clear();
  formatters.set(key, built);
  return built;
}

export function isKnownTimeZone(tz: string): boolean {
  try {
    formatter("ymd", tz);
    return true;
  } catch {
    return false;
  }
}

function intlOffsetMs(date: Date, tz: string): number {
  const p = Object.fromEntries(formatter("offset", tz).formatToParts(date).map((x) => [x.type, x.value]));
  const asUTC = Date.UTC(+p.year, +p.month - 1, +p.day, +p.hour, +p.minute, +p.second);
  return asUTC - date.getTime();
}

// Asking Intl about every session is most of the cost of a report. A zone keeps
// one offset for nearly every UTC day, so a day whose two ends agree is asked once.
const DAY_MS = 86_400_000;
const MAX_ZONE_DAYS = 50_000;
/** Offset by zone and UTC day. Null for a day that holds a change. */
const zoneDays = new Map<string, Map<number, number | null>>();
let zoneDayCount = 0;

/** Outside these years, and for an invalid date, Intl answers directly. */
const usesDays = (ms: number) => ms >= 0 && ms < Date.UTC(2100, 0, 1);

/** Offset of the whole second that holds `ms`. */
function secondOffsetMs(ms: number, tz: string): number {
  const day = Math.floor(ms / DAY_MS);
  let known = zoneDays.get(tz)?.get(day);
  if (known === undefined) {
    // Asked before anything is stored, so an unknown zone throws every time.
    const start = intlOffsetMs(new Date(day * DAY_MS), tz);
    known = start === intlOffsetMs(new Date((day + 1) * DAY_MS), tz) ? start : null;
    if (zoneDayCount >= MAX_ZONE_DAYS) {
      zoneDays.clear();
      zoneDayCount = 0;
    }
    const days = zoneDays.get(tz) ?? new Map<number, number | null>();
    zoneDays.set(tz, days.set(day, known));
    zoneDayCount++;
  }
  return known ?? intlOffsetMs(new Date(Math.floor(ms / 1000) * 1000), tz);
}

/** The instant moved by its zone offset, so its UTC fields read as the local wall clock. */
function wallClock(date: Date, tz: string): Date {
  return new Date(date.getTime() + secondOffsetMs(date.getTime(), tz));
}

/** Offset (local - UTC) in ms for the given instant in `tz`. */
export function tzOffsetMs(date: Date, tz: string): number {
  const ms = date.getTime();
  // Intl reports whole seconds, so the instant's milliseconds have always come off the offset.
  return usesDays(ms) ? secondOffsetMs(ms, tz) - ms % 1000 : intlOffsetMs(date, tz);
}

/** Convert a wall-clock time in `tz` to the corresponding UTC instant. */
export function wallToUtc(
  y: number,
  m: number,
  d: number,
  h: number,
  mi: number,
  s: number,
  tz: string,
): Date {
  const guess = Date.UTC(y, m - 1, d, h, mi, s);
  const off = tzOffsetMs(new Date(guess), tz);
  return new Date(guess - off);
}

export function localYMD(date: Date, tz: string): { y: number; m: number; d: number } {
  if (usesDays(date.getTime())) {
    const local = wallClock(date, tz);
    return { y: local.getUTCFullYear(), m: local.getUTCMonth() + 1, d: local.getUTCDate() };
  }
  const p = Object.fromEntries(formatter("ymd", tz).formatToParts(date).map((x) => [x.type, x.value]));
  return { y: +p.year, m: +p.month, d: +p.day };
}

export function localDateString(date: Date, tz: string): string {
  const { y, m, d } = localYMD(date, tz);
  return `${y}-${String(m).padStart(2, "0")}-${String(d).padStart(2, "0")}`;
}

/** "YYYY-MM" of the calendar month before `date`'s local month. */
export function previousMonthPeriod(date: Date, tz: string): string {
  const { y, m } = localYMD(date, tz);
  const py = m === 1 ? y - 1 : y;
  const pm = m === 1 ? 12 : m - 1;
  return `${py}-${String(pm).padStart(2, "0")}`;
}

/** The first instant of the local day after `date`'s. That is 01:00 where a clock change skips midnight. */
export function nextLocalMidnightUtc(date: Date, tz: string): Date {
  const { y, m, d } = localYMD(date, tz);
  const sameDay = (ms: number) => {
    const day = localYMD(new Date(ms), tz);
    return day.y === y && day.m === m && day.d === d;
  };
  const startsNextDay = (ms: number) => ms > date.getTime() && !sameDay(ms) && sameDay(ms - 1);
  const wall = Date.UTC(y, m - 1, d + 1); // Date.UTC rolls over month/year
  // A clock change near midnight can give the first guess the wrong side's offset.
  const first = wall - tzOffsetMs(new Date(wall), tz);
  if (startsNextDay(first)) return new Date(first);
  const second = wall - tzOffsetMs(new Date(first), tz);
  if (startsNextDay(second)) return new Date(second);
  let before = date.getTime(), after = before + 48 * 3_600_000;
  while (after - before > 1) {
    const middle = Math.floor((before + after) / 2);
    if (sameDay(middle)) before = middle;
    else after = middle;
  }
  return new Date(after);
}

/** The first instant of a calendar date ("YYYY-MM-DD") in `tz`, the same start of day that sessions are split at. */
export function localDayStartUtc(date: string, tz: string): Date {
  const [y, m, d] = date.split("-").map(Number);
  // No clock change moves midday into another date.
  return nextLocalMidnightUtc(wallToUtc(y, m, d - 1, 12, 0, 0, tz), tz);
}

const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September",
  "October", "November", "December"];

/** e.g. "Monday, June 29, 2026" */
export function formatDateLabel(date: Date, tz: string): string {
  if (!usesDays(date.getTime())) return formatter("label", tz).format(date);
  const local = wallClock(date, tz);
  return `${WEEKDAYS[local.getUTCDay()]}, ${MONTHS[local.getUTCMonth()]} ${local.getUTCDate()}, ${local.getUTCFullYear()}`;
}

/** e.g. "10:00" (24-hour) */
export function formatHM(date: Date, tz: string): string {
  if (!usesDays(date.getTime())) return formatter("hm", tz).format(date);
  const local = wallClock(date, tz);
  return `${String(local.getUTCHours()).padStart(2, "0")}:${String(local.getUTCMinutes()).padStart(2, "0")}`;
}

export type ReportPeriod = {
  kind: "month" | "week" | "range";
  start: string;
  end: string;
};

/** Interpret a validated YYYY-MM month or YYYY-MM-DD seven-day start once.
 * Calendar dates use an exclusive end, independently of the report timezone. */
export function parseReportPeriod(period: string): ReportPeriod {
  // Scheduled ranges use inclusive dates so attachment names match the report.
  if (period.includes("_to_")) {
    const [start, last] = period.split("_to_");
    const end = new Date(Date.parse(last + "T00:00:00Z") + 86400000).toISOString().slice(0, 10);
    return { kind: "range", start, end };
  }
  const [y, m, d] = period.split("-").map(Number);
  const kind = d === undefined ? "month" : "week";
  const start = new Date(Date.UTC(y, m - 1, d ?? 1));
  const end = kind === "month" ? new Date(Date.UTC(y, m, 1)) : new Date(Date.UTC(y, m - 1, d + 7));
  return { kind, start: start.toISOString().slice(0, 10), end: end.toISOString().slice(0, 10) };
}

export function reportDateBounds(period: string): { start: string; end: string } {
  const { start, end } = parseReportPeriod(period);
  return { start, end };
}

export function reportPeriodTitle(period: string): string {
  const { kind, start, end } = parseReportPeriod(period);
  if (kind !== "month") {
    const last = new Date(Date.parse(end + "T00:00:00Z") - 86400000).toISOString().slice(0, 10);
    return `${start} to ${last}`;
  }
  return new Intl.DateTimeFormat("en-US", {
    timeZone: "UTC",
    month: "long",
    year: "numeric",
  }).format(new Date(start + "T00:00:00Z"));
}

export function reportBoundsUtc(period: string, timezone: string): { start: Date; end: Date } {
  const dates = reportDateBounds(period);
  return { start: localDayStartUtc(dates.start, timezone), end: localDayStartUtc(dates.end, timezone) };
}
