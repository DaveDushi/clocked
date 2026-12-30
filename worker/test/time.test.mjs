import assert from "node:assert/strict";
import { test } from "node:test";
import { resolveProjectTime } from "../.tmp-test/project-time.js";
import { summarizeMonth } from "../.tmp-test/report.js";
import { formatDateLabel, formatHM, localDateString, localYMD, nextLocalMidnightUtc, tzOffsetMs } from "../.tmp-test/time.js";

// The same answers asked of Intl for every instant, with no shortcut.
const ZONES = ["UTC", "America/New_York", "Asia/Jerusalem", "Europe/London", "Australia/Lord_Howe", "Asia/Kathmandu",
  "Pacific/Chatham", "America/St_Johns", "Asia/Kolkata", "Africa/Casablanca", "Pacific/Apia", "America/Sao_Paulo"];
const MINUTE = 60_000, DAY = 86_400_000;
const two = { month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit" };
function reference(tz) {
  const build = (options) => new Intl.DateTimeFormat("en-US", { ...options, timeZone: tz });
  const wall = build({ hourCycle: "h23", year: "numeric", ...two });
  const label = build({ weekday: "long", month: "long", day: "numeric", year: "numeric" });
  const hm = build({ hourCycle: "h23", hour: "2-digit", minute: "2-digit" });
  const parts = (ms) => Object.fromEntries(wall.formatToParts(ms).map((part) => [part.type, part.value]));
  const dateOf = (p) => `${p.year}-${p.month}-${p.day}`;
  // Found by looking for the first millisecond of another date, so no offset arithmetic is involved.
  const ends = new Map();
  const endOfDay = (ms, date) => {
    if (!ends.has(date)) {
      let before = ms, after = ms + 2 * DAY;
      while (after - before > 1) {
        const middle = Math.floor((before + after) / 2);
        if (dateOf(parts(middle)) === date) before = middle; else after = middle;
      }
      ends.set(date, after);
    }
    return ends.get(date);
  };
  return (ms) => {
    const p = parts(ms), date = dateOf(p);
    return [Date.UTC(p.year, p.month - 1, p.day, p.hour, p.minute, p.second) - ms, date, hm.format(ms), label.format(ms), endOfDay(ms, date)];
  };
}
const answers = (ms, tz) => {
  const date = new Date(ms);
  return [tzOffsetMs(date, tz), localDateString(date, tz), formatHM(date, tz), formatDateLabel(date, tz), nextLocalMidnightUtc(date, tz).getTime()];
};

for (const tz of ZONES) {
  test(`${tz}: offsets, dates and labels equal Intl's through 2026 and around every change`, () => {
    const expected = reference(tz);
    const same = (ms) => assert.deepEqual(answers(ms, tz), expected(ms), new Date(ms).toISOString());
    const start = Date.UTC(2026, 0, 1);
    let changes = 0;
    for (let day = start; day < Date.UTC(2027, 0, 1); day += DAY) {
      same(day + 13 * 3_600_000 + 7 * MINUTE + 123);
      if (expected(day)[0] === expected(day + DAY)[0]) continue;
      changes++;
      for (let at = day - DAY / 2; at < day + 1.5 * DAY; at += 15 * MINUTE) for (const ms of [at - 1, at, at + 999]) same(ms);
    }
    if (["America/New_York", "Europe/London", "Australia/Lord_Howe"].includes(tz)) assert.equal(changes, 2, "the changes were really tested");
  });
}

test("every local day ends after it began and exactly where the next date starts, beside clock changes too", () => {
  for (const tz of ["Asia/Jerusalem", "Australia/Sydney", "Pacific/Auckland", "Africa/Cairo", "America/Santiago", "America/Havana", "Australia/Lord_Howe"]) {
    for (let at = Date.UTC(2026, 0, 1); at < Date.UTC(2028, 0, 1); at += 30 * MINUTE) {
      const date = localDateString(new Date(at), tz), next = nextLocalMidnightUtc(new Date(at), tz).getTime();
      const where = `${tz} ${new Date(at).toISOString()}`;
      assert.ok(next > at, where);
      assert.notEqual(localDateString(new Date(next), tz), date, where);
      assert.equal(localDateString(new Date(next - 1), tz), date, where);
    }
  }
});

const row = (timezone, start_utc, end_utc) =>
  ({ id: "s1", start_utc, end_utc, start_reason: "unlock", end_reason: "lock", timezone, user_id: "ann", edited_by: null, replaces_id: null });

test("a late session beside a clock change is split between its two days", () => {
  const split = (timezone, start_utc, end_utc, period) => {
    const { report, sessions } = summarizeMonth([row(timezone, start_utc, end_utc)], period, "UTC", new Date("2028-01-01T00:00:00Z"));
    return [report.days.filter((day) => day.minutes).map((day) => [day.date, day.minutes]), sessions.map((s) => [s.startMin, s.endMin])];
  };
  assert.deepEqual(split("Asia/Jerusalem", "2027-03-25T20:30:00Z", "2027-03-25T22:30:00Z", "2027-03"),
    [[["2027-03-25", 90], ["2027-03-26", 30]], [[1350, 1440], [0, 30]]]);
  assert.deepEqual(split("Australia/Sydney", "2026-10-03T12:00:00Z", "2026-10-03T14:30:00Z", "2026-10"),
    [[["2026-10-03", 120], ["2026-10-04", 30]], [[1320, 1440], [0, 30]]]);
  // Santiago goes from 23:59 to 01:00.
  assert.deepEqual(split("America/Santiago", "2026-09-06T03:00:00Z", "2026-09-06T04:30:00Z", "2026-09"),
    [[["2026-09-05", 60], ["2026-09-06", 30]], [[1380, 1440], [60, 90]]]);
});

test("a period that ends or starts beside a clock change keeps every minute, on the right day", () => {
  const days = (tz, start, end, period) => {
    const { report, spanByDate } = summarizeMonth([row(tz, start, end)], period, "UTC", new Date("2030-01-01T00:00:00Z"));
    const visible = report.days.reduce((sum, day) => sum + (spanByDate.get(day.date)?.minutes ?? 0), 0);
    assert.equal(visible, report.totalMinutes, `${tz} ${period}`);
    return report.days.filter((day) => day.minutes).map((day) => [day.date, day.minutes]);
  };
  const jerusalem = (period) => days("Asia/Jerusalem", "2027-10-30T19:00:00Z", "2027-10-31T02:00:00Z", period);
  assert.deepEqual(jerusalem("2027-10-24"), [["2027-10-30", 120]]);
  assert.deepEqual(jerusalem("2027-10-17_to_2027-10-30"), [["2027-10-30", 120]]);
  assert.deepEqual(jerusalem("2027-10-31"), [["2027-10-31", 300]]);
  const autumn = (period) => days("Australia/Sydney", "2029-03-31T10:00:00Z", "2029-03-31T16:00:00Z", period);
  assert.deepEqual(autumn("2029-03"), [["2029-03-31", 180]]);
  assert.deepEqual(autumn("2029-04"), [["2029-04-01", 180]]);
  const spring = (period) => days("Australia/Sydney", "2028-09-30T12:00:00Z", "2028-09-30T16:00:00Z", period);
  assert.deepEqual(spring("2028-09"), [["2028-09-30", 120]]);
  assert.deepEqual(spring("2028-10"), [["2028-10-01", 120]]);
});

test("a project span fills the evening before a midnight the clocks skip", () => {
  const { worked, report } = summarizeMonth([row("Africa/Cairo", "2027-04-29T18:00:00Z", "2027-04-29T23:00:00Z")],
    "2027-04", "UTC", new Date("2028-01-01T00:00:00Z"));
  const { projectSpans } = resolveProjectTime(worked, [{ id: "c1", project_id: "p1", created_at: 1, at_ms: 0 }], [],
    new Map([["p1", { name: "Alpha", color: "#123456" }]]), report.totalMinutes);
  assert.deepEqual(projectSpans.map((s) => [s.date, s.startMin, s.endMin, s.minutes]),
    [["2027-04-29", 1200, 1440, 240], ["2027-04-30", 60, 120, 60]]);
});

test("an unknown zone and an invalid date throw every time", () => {
  for (const [date, tz] of [[new Date(0), "Mars/Base"], [new Date(NaN), "UTC"]]) {
    for (const helper of [tzOffsetMs, localYMD, formatHM, formatDateLabel, nextLocalMidnightUtc]) {
      for (let i = 0; i < 2; i++) assert.throws(() => helper(date, tz), RangeError);
    }
  }
});

test("dates outside the cached years still equal Intl's", () => {
  const expected = reference("America/New_York");
  for (const ms of [Date.UTC(1955, 6, 4, 3, 30, 15, 250), -1, 0, Date.UTC(2100, 0, 1) - 1, Date.UTC(2100, 0, 1), Date.UTC(2140, 6, 4, 3, 30)]) {
    assert.deepEqual(answers(ms, "America/New_York"), expected(ms), new Date(ms).toISOString());
  }
});
