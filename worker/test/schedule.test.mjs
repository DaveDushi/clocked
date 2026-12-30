import assert from "node:assert/strict";
import { test } from "node:test";
import {
  isScheduleDue,
  isValidSendDay,
  isValidSendTime,
  isValidTimeZone,
  periodForSchedule,
} from "../.tmp-test/schedule.js";

test("delivery schedule fields are strictly validated", () => {
  assert.equal(isValidSendDay(0), true);
  assert.equal(isValidSendDay(28), true);
  assert.equal(isValidSendDay(99), true);
  assert.equal(isValidSendDay(29), false);
  assert.equal(isValidSendDay("1"), false);

  assert.equal(isValidSendTime("00:00"), true);
  assert.equal(isValidSendTime("23:59"), true);
  assert.equal(isValidSendTime("9:00"), false);
  assert.equal(isValidSendTime("24:00"), false);

  assert.equal(isValidTimeZone("UTC"), true);
  assert.equal(isValidTimeZone("America/New_York"), true);
  assert.equal(isValidTimeZone("Not/A_Timezone"), false);
});

test("a schedule is due at its wall-clock minute in its timezone", () => {
  const schedule = { day: 1, time: "09:30", timezone: "America/New_York" };
  assert.equal(isScheduleDue(schedule, new Date("2026-09-01T13:30:00Z")), true);
  assert.equal(isScheduleDue(schedule, new Date("2026-09-01T13:29:00Z")), false);
  assert.equal(isScheduleDue(schedule, new Date("2026-09-02T13:30:00Z")), false);
  assert.equal(periodForSchedule(schedule, new Date("2026-09-01T13:30:00Z")), "2026-08");
});

test("last-day schedules account for month length and non-hour offsets", () => {
  const schedule = { day: 99, time: "12:45", timezone: "Asia/Kolkata" };
  assert.equal(isScheduleDue(schedule, new Date("2026-02-28T07:15:00Z")), true);
  assert.equal(isScheduleDue(schedule, new Date("2026-02-27T07:15:00Z")), false);
});

test("DST gaps and repeats resolve to one stable instant", () => {
  const spring = { day: 8, time: "02:30", timezone: "America/New_York" };
  assert.equal(isScheduleDue(spring, new Date("2026-03-08T07:30:00Z")), true);

  const fall = { day: 1, time: "01:30", timezone: "America/New_York" };
  assert.equal(isScheduleDue(fall, new Date("2026-11-01T05:30:00Z")), true);
  assert.equal(isScheduleDue(fall, new Date("2026-11-01T06:30:00Z")), false);
});

test("a delivery just after midnight still goes out once on the day the clocks change", () => {
  // Sydney and Jerusalem spring forward later that night, Cairo skips midnight, and Santiago has just repeated an hour.
  for (const [timezone, day, time, due] of [
    ["Australia/Sydney", 1, "00:30", "2028-09-30T14:30:00Z"],
    ["Asia/Jerusalem", 26, "00:30", "2027-03-25T22:30:00Z"],
    ["Africa/Cairo", 99, "00:30", "2027-04-29T22:30:00Z"],
    ["America/Santiago", 4, "00:30", "2027-04-04T04:30:00Z"],
  ]) {
    const at = Date.parse(due), hits = [];
    for (let t = at - 5 * 3_600_000; t <= at + 5 * 3_600_000; t += 60_000) {
      if (isScheduleDue({ day, time, timezone }, new Date(t))) hits.push(new Date(t).toISOString());
    }
    assert.deepEqual(hits, [new Date(at).toISOString()], timezone);
  }
});

test("a send time that exists on a clock-change day goes out at that time", () => {
  const rows = [
    ["America/Los_Angeles", 7, "08:00", "2027-03-14T15:00:00Z"],
    ["America/Los_Angeles", 7, "08:00", "2027-11-07T16:00:00Z"],
    ["America/New_York", 7, "06:00", "2027-03-14T10:00:00Z"],
    ["America/New_York", 7, "03:00", "2027-03-14T07:00:00Z"],
    ["America/New_York", 7, "05:59", "2027-11-07T10:59:00Z"],
    ["Asia/Jerusalem", 5, "01:30", "2027-03-25T23:30:00Z"],
    ["America/Los_Angeles", 7, "08:00", "2027-03-07T16:00:00Z"],
  ];
  for (const [timezone, day, time, due] of rows) {
    const at = Date.parse(due);
    const fired = [];
    for (let t = at - 5 * 3_600_000; t <= at + 5 * 3_600_000; t += 60_000) {
      if (isScheduleDue({ frequency: "weekly", day, time, timezone }, new Date(t))) fired.push(new Date(t).toISOString());
    }
    assert.deepEqual(fired, [new Date(at).toISOString()], `${timezone} ${time}`);
  }
});

test("disabled schedules never become due", () => {
  const schedule = { day: 0, time: "06:00", timezone: "UTC" };
  assert.equal(isScheduleDue(schedule, new Date("2026-09-01T06:00:00Z")), false);
});

test("weekly delivery follows local weekdays and reports the prior seven complete dates", () => {
  const schedule = { frequency: "weekly", day: 1, time: "09:30", timezone: "Asia/Tokyo" };
  assert.equal(isScheduleDue(schedule, new Date("2026-01-05T00:30:00Z")), true);
  assert.equal(isScheduleDue(schedule, new Date("2026-01-05T00:29:00Z")), false);
  assert.equal(isScheduleDue(schedule, new Date("2026-01-06T00:30:00Z")), false);
  assert.equal(periodForSchedule(schedule, new Date("2026-01-05T00:30:00Z")), "2025-12-29");
  assert.equal(isScheduleDue({ ...schedule, day: 0 }, new Date("2026-01-05T00:30:00Z")), false);
  const sunday = { frequency: "weekly", day: 7, time: "01:30", timezone: "America/New_York" };
  assert.equal(isScheduleDue(sunday, new Date("2026-11-01T05:30:00Z")), true);
  assert.equal(isScheduleDue(sunday, new Date("2026-11-01T06:30:00Z")), false);
  assert.equal(isScheduleDue({ ...sunday, time: "02:30" }, new Date("2026-03-08T07:30:00Z")), true);
});
