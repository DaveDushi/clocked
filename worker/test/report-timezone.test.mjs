import assert from "node:assert/strict";
import { test } from "node:test";
import { buildTimesheet, timezoneForLocalDate, validTimezoneOr } from "../.tmp-test/report.js";
import { formatDateLabel, formatHM, localYMD, wallToUtc } from "../.tmp-test/time.js";

function envWithSessions(sessions) {
  return {
    REPORT_TZ: "UTC",
    DB: {
      prepare(sql) {
        return {
          bind() {
            return this;
          },
          async all() {
            if (sql.includes("FROM sessions")) return { results: sessions };
            return { results: [] };
          },
          async first() {
            return sql.includes("track_projects") ? { track_projects: 0 } : null;
          },
        };
      },
    },
  };
}

test("an unknown zone is refused every time and never affects a known one", () => {
  for (let i = 0; i < 2; i++) {
    assert.throws(() => wallToUtc(2026, 9, 1, 0, 0, 0, "Not/AZone"), RangeError);
    assert.equal(validTimezoneOr("Not/AZone", "UTC"), "UTC");
    assert.equal(validTimezoneOr("asia/tokyo", "UTC"), "asia/tokyo");
  }
  const at = new Date("2026-08-31T15:30:00Z");
  assert.deepEqual([formatDateLabel(at, "Asia/Tokyo"), formatHM(at, "Asia/Tokyo")], ["Tuesday, September 1, 2026", "00:30"]);
  assert.deepEqual([formatDateLabel(at, "UTC"), formatHM(at, "UTC")], ["Monday, August 31, 2026", "15:30"]);
  const ymd = localYMD(at, "UTC");
  ymd.d = 1;
  assert.equal(localYMD(at, "UTC").d, 31);
});

test("CSV report uses the explicitly supplied user timezone", async () => {
  const env = envWithSessions([
    {
      start_utc: "2026-09-01T00:30:00.000Z",
      end_utc: "2026-09-01T02:00:00.000Z",
      timezone: null,
    },
  ]);

  const { csv } = await buildTimesheet({ scope: { kind: "personal" }, env, period: "2026-09", userId: "user-1", timezone: "Asia/Jerusalem" });

  assert.match(csv, /Tuesday, September 1, 2026.*03:30,05:00/);
  assert.doesNotMatch(csv, /00:30,02:00/);
});

test("CSV renders travel days in the timezone captured on each session", async () => {
  const env = envWithSessions([
    {
      start_utc: "2026-09-01T13:00:00.000Z",
      end_utc: "2026-09-01T14:00:00.000Z",
      timezone: "America/New_York",
    },
    {
      start_utc: "2026-09-10T13:00:00.000Z",
      end_utc: "2026-09-10T14:00:00.000Z",
      timezone: "Asia/Jerusalem",
    },
  ]);

  const { csv } = await buildTimesheet({ scope: { kind: "personal" }, env, period: "2026-09", userId: "traveler", timezone: "UTC" });

  assert.match(csv, /Tuesday, September 1, 2026.*09:00,10:00/);
  assert.match(csv, /Thursday, September 10, 2026.*16:00,17:00/);
});

test("manual entries use where the desktop was on that local day", async () => {
  const env = envWithSessions([
    // 2026-09-02 03:00Z is still Sep 1 in New York, so it must not count for Sep 2.
    { start_utc: "2026-09-02T03:00:00.000Z", timezone: "America/New_York" },
    { start_utc: "2026-09-02T13:00:00.000Z", timezone: "America/New_York" },
  ]);

  assert.equal(
    await timezoneForLocalDate(env, "traveler", "2026-09-02", "Asia/Jerusalem"),
    "America/New_York",
  );
  assert.equal(
    await timezoneForLocalDate(env, "traveler", "2026-09-03", "Asia/Jerusalem"),
    "Asia/Jerusalem",
  );
});
