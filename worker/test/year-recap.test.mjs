import assert from "node:assert/strict";
import { test } from "node:test";
import { buildTimesheet } from "../.tmp-test/report.js";
import { buildYearRecap, defaultRecapYear, handleYearRecap } from "../.tmp-test/year-recap.js";
import { yearPageResponse } from "../.tmp-test/year-page.js";
import { testDatabase } from "./helpers/database.mjs";

const NOW = new Date("2026-12-28T12:00:00Z");

function fixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  const user = sqlite.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES (?, ?, ?, 1, 1, 1)");
  for (const id of ["alice", "bob"]) user.run(id, id, id + "@example.test");
  const insert = sqlite.prepare("INSERT INTO sessions (id, user_id, start_utc, end_utc, timezone, start_reason, end_reason) VALUES (?, ?, ?, ?, ?, ?, 'lock')");
  let count = 0;
  const env = { DB, REPORT_TZ: "UTC" };
  return {
    env, sqlite,
    session(start, end, { user = "alice", zone = "UTC", reason = "unlock" } = {}) {
      insert.run("s" + ++count, user, start + ":00Z", end + ":00Z", zone, reason);
    },
    recap: (year = 2026, userId = "alice") => buildYearRecap(env, userId, year, "UTC", NOW),
  };
}
/** Five weekdays, 09:00-12:00 and 13:00-17:00, from Monday March 2. */
function week({ session }, first = 2, month = "03") {
  for (let d = first; d < first + 5; d++) {
    const date = `2026-${month}-${String(d).padStart(2, "0")}`;
    session(date + "T09:00", date + "T12:00");
    session(date + "T13:00", date + "T17:00");
  }
}

test("a year totals the same minutes as its timesheets, counting overlaps once", async (t) => {
  const f = fixture(t);
  week(f);
  f.session("2026-03-02T10:00", "2026-03-02T14:00"); // second computer, covers the lunch gap
  f.session("2026-06-30T22:00", "2026-07-01T02:00"); // splits across months
  const recap = await f.recap();
  let total = 0;
  for (const period of ["2026-03", "2026-06", "2026-07"]) {
    total += (await buildTimesheet({ env: f.env, period, userId: "alice", timezone: "UTC", scope: { kind: "personal" }, now: NOW })).report.totalMinutes;
  }
  assert.equal(recap.totalMinutes, total);
  assert.equal(recap.totalMinutes, 5 * 420 + 60 + 240);
  for (const series of [recap.months, recap.weekdays, recap.hours]) {
    assert.equal(series.reduce((a, b) => a + b, 0), recap.totalMinutes);
  }
  assert.deepEqual([recap.months[5], recap.months[6]], [120, 120]);
  assert.equal(recap.activeDays, 7);
  assert.deepEqual(recap.activeDates, ["2026-03-02", "2026-03-03", "2026-03-04", "2026-03-05", "2026-03-06", "2026-06-30", "2026-07-01"]);
  assert.deepEqual(recap.longestDay, { date: "2026-03-02", minutes: 480, startMin: 540, endMin: 1020 });
  assert.deepEqual(recap.breaks, { count: 4, minutes: 240 });
  assert.equal(recap.typicalStart, 540);
  assert.equal(recap.typicalEnd, 1020);
  assert.equal(recap.through, "2026-12-28");
});

test("year edges follow the recorded timezone", async (t) => {
  const f = fixture(t);
  week(f);
  f.session("2025-12-31T21:00", "2025-12-31T23:00", { zone: "Asia/Jerusalem" }); // 23:00-01:00 local
  const recap = await f.recap();
  assert.equal(recap.months[0], 60);
  assert.equal(recap.hours[0], 60);
});

test("reserve duty is not presented as time off", async (t) => {
  const f = fixture(t);
  week(f);            // Mar 2-6
  week(f, 16);        // Mar 16-20, after 9 days away
  week(f, 20, "04");  // Apr 20-24, after 30 days away
  assert.deepEqual((await f.recap()).timeOff, { start: "2026-03-21", end: "2026-04-19", days: 30 });
  f.sqlite.exec("INSERT INTO tzav8 (user_id, start, end, weekdays) VALUES ('alice', '2026-04-01', '2026-04-10', '12345')");
  assert.deepEqual((await f.recap()).timeOff, { start: "2026-03-07", end: "2026-03-15", days: 9 });
});

test("a recap covers only the requested account and needs enough days", async (t) => {
  const f = fixture(t);
  week(f);
  f.session("2026-03-02T00:00", "2026-03-02T23:00", { user: "bob" });
  assert.equal((await f.recap()).totalMinutes, 2100);
  assert.deepEqual(await f.recap(2026, "bob"), { ready: false, year: 2026, activeDays: 1 });
  assert.deepEqual(await f.recap(2025), { ready: false, year: 2025, activeDays: 0 });
});

test("working style comes from recorded hours", async (t) => {
  const f = fixture(t);
  week(f);
  assert.equal((await f.recap()).style, "diver");
  for (let d = 2; d < 7; d++) f.session(`2026-03-0${d}T21:00`, `2026-03-0${d}T23:30`);
  assert.equal((await f.recap()).style, "night");
});

test("the default year is the current one in December and the last one after it", () => {
  assert.equal(defaultRecapYear(NOW, "UTC"), 2026);
  assert.equal(defaultRecapYear(new Date("2027-01-10T00:00:00Z"), "UTC"), 2026);
  assert.equal(defaultRecapYear(new Date("2026-12-31T23:00:00Z"), "Asia/Jerusalem"), 2026);
});

test("the endpoint rejects bad years and is never cached", async (t) => {
  const f = fixture(t);
  const get = (query) => handleYearRecap(new URL("https://clocked.test/api/year" + query), f.env, "alice", "UTC", NOW);
  for (const year of ["", "abc", "1999", "2027", "2026.5"]) assert.equal((await get("?year=" + year)).status, 400, year);
  const response = await get("");
  assert.equal(response.status, 200);
  assert.equal(response.headers.get("cache-control"), "no-store");
});

test("the page script parses and the page stays out of search results", async () => {
  const html = await yearPageResponse().text();
  assert.match(html, /name="robots" content="noindex"/);
  const script = /<script>([\s\S]*?)<\/script>/.exec(html)[1];
  assert.doesNotThrow(() => new Function(script));
  // Browsers refuse a top-level const with one of these names, and the whole script stops.
  assert.doesNotMatch(script, /^(?:const|let) (?:top|window|document|location)\b/m);
});
