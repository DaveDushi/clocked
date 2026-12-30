// Pure helpers for the signed-in workspace. Serialized into the dashboard like
// createTimesheetView, so the factory must keep every dependency inside it and
// use object methods (bundler name helpers would otherwise leak in).
export function createWorkspaceModel() {
  const CAUSES: Record<string, string> = {
    idle: "Idle timeout",
    lock: "Screen locked",
    suspend: "Computer asleep",
    shutdown: "Computer shut down",
    quit: "App closed",
    crash: "App stopped unexpectedly",
    manual: "Manual clock-out",
    limit: "Stopped at the 8-hour phone limit",
    entry: "End of entered time",
  };
  const REASONS: Record<string, string> = {
    start: "app opened", resume: "computer woke", unlock: "computer unlocked", active: "activity",
    call: "call", manual: "manual", idle: "no activity", lock: "screen locked",
    suspend: "computer asleep", shutdown: "computer shut down", quit: "app closed", crash: "app stopped", app: "app",
    phone: "iPhone", limit: "8-hour limit (needs review)",
  };
  const WORK_SHADES = ["#49351d", "#705025", "#a57732", "#cf9845", "#f2b653"];
  const WORK_LEVELS = ["Under 2 hours", "2 to under 4 hours", "4 to under 6 hours", "6 to under 8 hours", "8 hours or more"];
  let monthFormat: Intl.DateTimeFormat | undefined;
  let longDayFormat: Intl.DateTimeFormat | undefined;
  let shortDayFormat: Intl.DateTimeFormat | undefined;

  const model = {
    WORK_SHADES,
    WORK_LEVELS,

    pad(n: number): string { return String(n).padStart(2, "0"); },

    /** 450 -> "7h 30m". */
    duration(minutes: number): string {
      const total = Math.max(0, Math.round(minutes || 0));
      return Math.floor(total / 60) + "h " + model.pad(total % 60) + "m";
    },

    /** Under an hour as minutes only: 45 -> "45m". */
    shortDuration(minutes: number): string {
      const total = Math.max(0, Math.round(minutes || 0));
      return total < 60 ? total + "m" : model.duration(total);
    },

    rate(value: number): string { return (Math.round((value || 0) * 10) / 10).toFixed(1); },

    period(y: number, m: number): string { return y + "-" + model.pad(m); },

    shiftPeriod(period: string, delta: number): string {
      const [y, m] = period.split("-").map(Number);
      const date = new Date(Date.UTC(y, m - 1 + delta, 1));
      return model.period(date.getUTCFullYear(), date.getUTCMonth() + 1);
    },

    addDays(date: string, count: number): string {
      return new Date(Date.parse(date + "T00:00:00Z") + count * 86400000).toISOString().slice(0, 10);
    },

    /** Weekdays after `last` and before `today`, so today never counts as missed. */
    missedWeekdays(last: string, today: string): number {
      let missed = 0;
      for (let date = model.addDays(last, 1); date < today && missed < 60; date = model.addDays(date, 1)) {
        const day = new Date(date + "T00:00:00Z").getUTCDay();
        if (day > 0 && day < 6) missed++;
      }
      return missed;
    },

    isDue(date: string, time: string, now: { date: string; time: string }): boolean {
      return date > now.date || (date === now.date && time > now.time);
    },

    // Local calendar dates keep the same fortnight across daylight saving changes.
    matchesDelivery(date: string, schedule: { frequency?: string; startDate?: string; day: number }): boolean {
      if (!schedule.day) return false;
      const day = Number(date.slice(-2));
      switch (schedule.frequency) {
        case "biweekly":
          return !!schedule.startDate && date >= schedule.startDate &&
            (Date.parse(date) - Date.parse(schedule.startDate)) % (14 * 86400000) === 0;
        case "weekly": return (new Date(date).getUTCDay() || 7) === schedule.day;
        case "semimonthly": return day === 1 || day === 16;
        default: return day === (schedule.day === 99 ? model.daysInMonth(date.slice(0, 7)) : schedule.day);
      }
    },

    deliveryRange(date: string, frequency?: string) {
      const month = date.slice(0, 7);
      const previous = model.shiftPeriod(month, -1);
      const end = model.addDays(date, -1);
      if (frequency === "semimonthly") return { start: date.endsWith("-16") ? month + "-01" : previous + "-16", end };
      if (frequency === "biweekly" || frequency === "weekly") return { start: model.addDays(date, frequency === "weekly" ? -7 : -14), end };
      return { start: previous + "-01", end: model.addDays(month + "-01", -1) };
    },

    /** The next automatic email after `now` (local to the schedule), or null when it is off. */
    nextSend(schedule: { day: number; time: string; weekly?: boolean; frequency?: string; startDate?: string }, now: { date: string; time: string }) {
      if (!schedule.day) return null;
      const frequency = schedule.weekly ? "weekly" : schedule.frequency;
      if (frequency && frequency !== "monthly") {
        const first = frequency === "biweekly" && schedule.startDate && schedule.startDate > now.date ? schedule.startDate : now.date;
        for (let i = 0; i <= 16; i++) {
          const date = model.addDays(first, i);
          if (model.matchesDelivery(date, { ...schedule, frequency }) && model.isDue(date, schedule.time, now)) return { date, period: "" };
        }
        return null;
      }
      for (let i = 0; i <= 1; i++) {
        const month = model.shiftPeriod(now.date.slice(0, 7), i);
        const date = month + "-" + model.pad(schedule.day === 99 ? model.daysInMonth(month) : schedule.day);
        if (model.isDue(date, schedule.time, now)) return { date, period: model.shiftPeriod(month, -1) };
      }
      return null;
    },

    /** Hour range that fits every day, so the bars in a list share one axis. */
    axis(days: readonly { start?: string; end?: string }[]): { from: number; to: number } {
      let from = 9 * 60, to = 17 * 60;
      for (const day of days) {
        if (!day.start || !day.end) continue;
        const start = model.minutesOf(day.start), end = model.minutesOf(day.end);
        from = Math.min(from, start);
        to = Math.max(to, end <= start ? 1440 : end);
      }
      return { from: Math.floor(from / 60) * 60, to: Math.ceil(to / 60) * 60 };
    },

    monthLabel(period: string): string {
      const [y, m] = period.split("-").map(Number);
      monthFormat ??= new Intl.DateTimeFormat("en-US", { timeZone: "UTC", month: "long", year: "numeric" });
      return monthFormat.format(new Date(Date.UTC(y, m - 1, 1)));
    },

    /** Current month first (in progress), then `count - 1` earlier months. */
    monthOptions(today: { y: number; m: number }, count: number, selected: string) {
      const current = model.period(today.y, today.m);
      const options = [];
      for (let i = 0; i < count; i++) {
        const value = model.shiftPeriod(current, -i);
        options.push({ value, label: model.monthLabel(value) + (i === 0 ? " (now)" : ""), current: i === 0 });
      }
      if (selected && selected < current && !options.some((o) => o.value === selected)) {
        options.push({ value: selected, label: model.monthLabel(selected), current: false });
      }
      return options;
    },

    dayLabel(date: string, long = false): string {
      const [y, m, d] = date.split("-").map(Number);
      const format = long
        ? longDayFormat ??= new Intl.DateTimeFormat("en-US", { timeZone: "UTC", weekday: "long", month: "long", day: "numeric" })
        : shortDayFormat ??= new Intl.DateTimeFormat("en-US", { timeZone: "UTC", weekday: "short", month: "short", day: "numeric" });
      return format.format(new Date(Date.UTC(y, m - 1, d)));
    },

    daysInMonth(period: string): number {
      const [y, m] = period.split("-").map(Number);
      return new Date(Date.UTC(y, m, 0)).getUTCDate();
    },

    /** Dates shown for a month: all of a past month, or day 1 through `today` for the current one. */
    visibleDates(period: string, today: string): string[] {
      const last = today.slice(0, 7) === period ? Number(today.slice(8, 10))
        : period < today.slice(0, 7) ? model.daysInMonth(period) : 0;
      const dates = [];
      for (let d = 1; d <= last; d++) dates.push(period + "-" + model.pad(d));
      return dates;
    },

    /** A single session of 14 hours or more usually means recording got stuck. Counted in whole minutes, like the server. */
    longSession(session: { sessionStartUtc: string; sessionEndUtc: string; checked?: boolean }): boolean {
      return !session.checked && Math.round((Date.parse(session.sessionEndUtc) - Date.parse(session.sessionStartUtc)) / 60000) >= 14 * 60;
    },

    causeLabel(cause: string): string { return CAUSES[cause] || "Reason not recorded"; },

    reasonLabel(reason: string | null): string {
      const key = String(reason || "").toLowerCase();
      return REASONS[key] || key || "not recorded";
    },

    minutesOf(clock: string): number {
      const [h, m] = clock.split(":").map(Number);
      return h * 60 + m;
    },

    /**
     * The sessions and breaks of one recorded day in time order. Sessions keep
     * their own times (overlaps included); breaks come from the server's merged
     * day so overlapping devices never invent a gap.
     */
    dayEntries(
      sessions: { id: string; date: string; startMin: number; endMin: number; startMs: number; endMs: number }[],
      day: { date: string; breaks: { start: string; end: string; minutes: number; cause: string }[] } | null,
    ) {
      const own = sessions.filter((s) => s.date === (day ? day.date : ""))
        .sort((a, b) => a.startMs - b.startMs || a.endMs - b.endMs);
      const entries: { kind: "session" | "break"; at: number; session?: typeof own[number]; overlaps?: boolean; gap?: { start: string; end: string; minutes: number; cause: string } }[] = own.map((session) => ({
        kind: "session" as const,
        at: session.startMin,
        session,
        overlaps: own.some((other) => other !== session && other.startMs < session.endMs && session.startMs < other.endMs),
      }));
      for (const gap of day ? day.breaks : []) entries.push({ kind: "break", at: model.minutesOf(gap.start), gap });
      return entries.sort((a, b) => a.at - b.at || (a.kind === "break" ? 1 : 0) - (b.kind === "break" ? 1 : 0));
    },

    /** Worked-time intensity: 0 = faintest (under 2h), 4 = brightest (8h or more). */
    workedLevel(minutes: number): number {
      return minutes < 120 ? 0 : minutes < 240 ? 1 : minutes < 360 ? 2 : minutes < 480 ? 3 : 4;
    },

    /** Break-grid opacity: recorded zero-break days stay faint, 120 minutes or more is strongest. */
    breakStrength(minutes: number): number {
      return minutes <= 0 ? 0.05 : Math.min(0.22 + (minutes / 120) * 0.68, 0.9);
    },

    /** Monday-first month grid: week columns, weekday rows. */
    calendar(period: string) {
      const [y, m] = period.split("-").map(Number);
      const offset = (new Date(Date.UTC(y, m - 1, 1)).getUTCDay() + 6) % 7;
      const last = model.daysInMonth(period);
      return { offset, last, weeks: Math.ceil((offset + last) / 7) };
    },

    /** Monday-first week columns covering `start` to `end`. */
    yearCalendar(year: number, start = year + "-01-01", end = year + "-12-31") {
      const first = Date.parse(start + "T00:00:00Z");
      const offset = (new Date(first).getUTCDay() + 6) % 7;
      const last = Math.round((Date.parse(end + "T00:00:00Z") - first) / 86400000) + 1;
      const weeks = Math.ceil((offset + last) / 7);
      const dates = Array.from({ length: weeks * 7 }, (_, index) => {
        const day = index - offset;
        return day < 0 || day >= last ? "" : new Date(first + day * 86400000).toISOString().slice(0, 10);
      });
      const months = [];
      for (let month = start.slice(0, 7); month <= end.slice(0, 7); month = model.shiftPeriod(month, 1)) {
        const day = Math.max(0, Math.round((Date.parse(month + "-01T00:00:00Z") - first) / 86400000));
        months.push({ label: new Intl.DateTimeFormat("en", { month: "short", timeZone: "UTC" }).format(new Date(month + "-01T00:00:00Z")), week: Math.floor((offset + day) / 7) });
      }
      return { weeks, dates, months };
    },

    weekGroups<T extends { date: string; minutes: number; breakMinutes: number }>(days: readonly T[]) {
      const groups = new Map<string, T[]>();
      for (const day of [...days].sort((a, b) => a.date.localeCompare(b.date))) {
        const date = new Date(day.date + "T00:00:00Z");
        date.setUTCDate(date.getUTCDate() - (date.getUTCDay() + 6) % 7);
        const key = date.toISOString().slice(0, 10);
        const group = groups.get(key) || [];
        group.push(day); groups.set(key, group);
      }
      return [...groups].map(([start, rows]) => ({ start, days: rows,
        minutes: rows.reduce((sum, day) => sum + day.minutes, 0),
        breakMinutes: rows.reduce((sum, day) => sum + day.breakMinutes, 0) }));
    },

    statsForDays(days: readonly { minutes: number; breakMinutes: number; breakCount: number }[]) {
      const workedMinutes = days.reduce((sum, day) => sum + day.minutes, 0);
      const breakMinutes = days.reduce((sum, day) => sum + day.breakMinutes, 0);
      const breakCount = days.reduce((sum, day) => sum + day.breakCount, 0);
      return { workedMinutes, breakMinutes, breakCount, recordedDays: days.length,
        avgBreakMinutes: days.length ? breakMinutes / days.length : 0,
        breaksPerDay: days.length ? breakCount / days.length : 0 };
    },

    sortMembers<T extends { name: string; stats: { recordedDays: number; workedMinutes: number; avgBreakMinutes: number; breaksPerDay: number } }>(members: T[], sort: string): T[] {
      return [...members].sort((a, b) => {
        if (sort === "name") return a.name.localeCompare(b.name);
        // People without recorded days have no rate to compare; keep them last.
        if (!a.stats.recordedDays || !b.stats.recordedDays) return (b.stats.recordedDays ? 1 : 0) - (a.stats.recordedDays ? 1 : 0) || a.name.localeCompare(b.name);
        const key = sort === "breaks" ? "breaksPerDay" : sort === "average" ? "avgBreakMinutes" : "workedMinutes";
        return b.stats[key] - a.stats[key] || a.name.localeCompare(b.name);
      });
    },

    median(values: number[]): number | null {
      if (!values.length) return null;
      const sorted = [...values].sort((a, b) => a - b);
      const mid = Math.floor(sorted.length / 2);
      return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
    },

    /** Facts shown next to a member before sending. Only recorded data, never a judgment. */
    sendFacts(member: { stats: { recordedDays: number }; enteredSessions: number }, referenceDays: number | null): string[] {
      const facts = [];
      if (member.enteredSessions > 0) {
        facts.push(member.enteredSessions + " session" + (member.enteredSessions === 1 ? "" : "s") + " entered or edited in the dashboard");
      }
      if (referenceDays != null && member.stats.recordedDays < referenceDays) {
        facts.push(member.stats.recordedDays + " recorded day" + (member.stats.recordedDays === 1 ? "" : "s") + " · team median " + referenceDays);
      }
      return facts;
    },

    /** Local date and time of an instant in `timezone`, for edit forms. */
    zonedParts(iso: string, timezone: string): { date: string; time: string } {
      const parts: Record<string, string> = {};
      for (const part of new Intl.DateTimeFormat("en-US", {
        timeZone: timezone, hourCycle: "h23", year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit",
      }).formatToParts(new Date(iso))) parts[part.type] = part.value;
      return { date: parts.year + "-" + parts.month + "-" + parts.day, time: parts.hour + ":" + parts.minute };
    },

    /** Whether `next` is the calendar day after `date` ("YYYY-MM-DD"). */
    isNextDay(date: string, next: string): boolean {
      const [y, m, d] = date.split("-").map(Number);
      const following = new Date(Date.UTC(y, m - 1, d + 1));
      return next === following.getUTCFullYear() + "-" + model.pad(following.getUTCMonth() + 1) + "-" + model.pad(following.getUTCDate());
    },

    initials(name: string): string {
      const words = String(name || "").replace(/@.*/, "").split(/[\s._-]+/).filter(Boolean);
      return ((words[0] || "?")[0] + (words.length > 1 ? words[words.length - 1][0] : "")).toUpperCase();
    },
  };
  return model;
}
