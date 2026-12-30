import assert from "node:assert/strict";
import { test } from "node:test";
import { isValidPeriod, parsePeriodParam } from "../.tmp-test/security.js";
import { planCap, orgPlan, TEAM_SEAT_CAP } from "../.tmp-test/plans.js";
import { pruneRateLimits, rateLimitAllowDurable } from "../.tmp-test/rate-limit.js";
import { MAX_SESSIONS_PER_REQUEST } from "../.tmp-test/ingest.js";
import { recordQueries, testDatabase } from "./helpers/database.mjs";

test("period validation accepts YYYY-MM only", () => {
  assert.equal(isValidPeriod("2026-06"), true);
  assert.equal(isValidPeriod("2026-13"), false);
  assert.equal(isValidPeriod("26-06"), false);
  assert.equal(isValidPeriod("not-a-period"), false);
  assert.equal(parsePeriodParam(null), null);
  assert.equal(parsePeriodParam("2026-01"), "2026-01");
  assert.equal(parsePeriodParam("bogus"), null);
});

test("unknown plan never grants a multi-seat org", () => {
  assert.equal(orgPlan(null), "single");
  assert.equal(orgPlan("{}"), "single");
  assert.equal(orgPlan(JSON.stringify({ plan: "bogus" })), "single");
  assert.equal(orgPlan(JSON.stringify({ plan: "team" })), "team");
  assert.equal(orgPlan(JSON.stringify({ plan: "teamplus" })), "team");
  assert.equal(planCap("single"), 1);
  assert.equal(planCap(undefined), 1);
  assert.equal(planCap("team"), TEAM_SEAT_CAP);
});

test("the rate limiter blocks after max, starts over once the window ends and fails closed", async (t) => {
  const { DB, sqlite } = testDatabase();
  t.mock.timers.enable({ apis: ["Date"], now: 1_000_000 });
  const queries = recordQueries(t, DB);
  const allow = (key = "a") => rateLimitAllowDurable(DB, key, 2, 60_000);
  const count = () => sqlite.prepare("SELECT count FROM rate_limit WHERE key='a'").get().count;
  assert.deepEqual([await allow(), await allow(), await allow()], [true, true, false]);
  assert.equal(queries.length, 3, "one statement per check");
  assert.equal(await allow("b"), true, "keys are independent");
  t.mock.timers.tick(59_999);
  assert.equal(await allow(), false);
  t.mock.timers.tick(1);
  assert.equal(await allow(), true);
  assert.equal(count(), 1);
  const errors = t.mock.method(console, "error", () => {});
  sqlite.close();
  assert.equal(await allow(), false);
  assert.equal(errors.mock.callCount(), 1);
});

test("pruning removes only finished rate-limit windows", async (t) => {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  t.mock.timers.enable({ apis: ["Date"], now: 1_000_000 });
  await rateLimitAllowDurable(DB, "done", 1, 1000);
  await rateLimitAllowDurable(DB, "open", 1, 1001);
  t.mock.timers.tick(1000);
  await pruneRateLimits(DB);
  assert.deepEqual(sqlite.prepare("SELECT key FROM rate_limit").all().map((row) => row.key), ["open"]);
  assert.equal(await rateLimitAllowDurable(DB, "done", 1, 1000), true, "a pruned key starts a new window");
  assert.equal(await rateLimitAllowDurable(DB, "open", 1, 1001), false);
});

test("security headers include HSTS only on https", async () => {
  const { withSecurityHeaders } = await import("../.tmp-test/security.js");
  const base = new Response("ok", { headers: { "content-type": "text/plain" } });
  const httpsReq = new Request("https://clocked.example/");
  const httpReq = new Request("http://localhost:8787/");
  const withHsts = withSecurityHeaders(base.clone(), httpsReq);
  const noHsts = withSecurityHeaders(base.clone(), httpReq);
  assert.ok(withHsts.headers.get("strict-transport-security")?.includes("max-age="));
  assert.equal(noHsts.headers.get("strict-transport-security"), null);
  assert.equal(withHsts.headers.get("x-content-type-options"), "nosniff");
});

test("JSON and CSV responses are never stored unless they say otherwise", async () => {
  const { withSecurityHeaders } = await import("../.tmp-test/security.js");
  const cache = (headers) => withSecurityHeaders(new Response("x", { headers })).headers.get("cache-control");
  assert.equal(cache({ "content-type": "application/json" }), "no-store");
  assert.equal(cache({ "content-type": "application/json; charset=utf-8" }), "no-store");
  assert.equal(cache({ "content-type": "text/csv" }), "no-store");
  assert.equal(cache({ "content-type": "application/json", "cache-control": "private, no-store" }), "private, no-store");
  assert.equal(cache({ "content-type": "text/html; charset=utf-8" }), null);
  assert.equal(cache({ "content-type": "image/png", "cache-control": "public, max-age=86400" }), "public, max-age=86400");
});

test("security headers preserve multiple Set-Cookie values", async () => {
  const { withSecurityHeaders } = await import("../.tmp-test/security.js");
  // Build a response the way auth libraries do (append each cookie).
  const headers = new Headers({ "content-type": "application/json" });
  headers.append("Set-Cookie", "a=1; Path=/; HttpOnly");
  headers.append("Set-Cookie", "b=2; Path=/; HttpOnly");
  headers.append("Set-Cookie", "c=; Max-Age=0; Path=/");
  const res = withSecurityHeaders(new Response("{}", { headers }));
  const cookies =
    typeof res.headers.getSetCookie === "function" ? res.headers.getSetCookie() : [];
  assert.ok(cookies.length >= 2, "expected multiple Set-Cookie headers, got " + cookies.length);
  assert.ok(cookies.some((c) => c.startsWith("a=")));
  assert.ok(cookies.some((c) => c.startsWith("b=")));
});

test("ingest batch cap is finite", () => {
  assert.ok(MAX_SESSIONS_PER_REQUEST > 0);
  assert.ok(MAX_SESSIONS_PER_REQUEST <= 1000);
});

test("calendar date validation rejects impossible days", async () => {
  const { isValidCalendarDate, sanitizeSessionReason, isSameOriginRequest, timingSafeEqual } =
    await import("../.tmp-test/security.js");
  assert.equal(isValidCalendarDate(2026, 2, 28), true);
  assert.equal(isValidCalendarDate(2026, 2, 29), false); // not a leap year
  assert.equal(isValidCalendarDate(2024, 2, 29), true);
  assert.equal(isValidCalendarDate(2026, 13, 1), false);
  assert.equal(isValidCalendarDate(1999, 6, 1), false);

  assert.equal(sanitizeSessionReason("unlock"), "unlock");
  assert.equal(sanitizeSessionReason("IDLE"), "idle");
  assert.equal(sanitizeSessionReason("  manual  "), "manual");
  assert.equal(sanitizeSessionReason("<script>"), null);
  assert.equal(sanitizeSessionReason(null), null);

  assert.equal(timingSafeEqual("abc", "abc"), true);
  assert.equal(timingSafeEqual("abc", "abd"), false);
  assert.equal(timingSafeEqual("ab", "abc"), false);

  const same = new Request("https://clocked.example/api/hours", {
    method: "POST",
    headers: { origin: "https://clocked.example" },
  });
  const cross = new Request("https://clocked.example/api/hours", {
    method: "POST",
    headers: { origin: "https://evil.example" },
  });
  const noOrigin = new Request("https://clocked.example/api/hours", { method: "POST" });
  assert.equal(isSameOriginRequest(same), true);
  assert.equal(isSameOriginRequest(cross), false);
  assert.equal(isSameOriginRequest(noOrigin), false);
});
