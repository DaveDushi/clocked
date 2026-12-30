import assert from "node:assert/strict";
import { test } from "node:test";
import { runnerImport } from "vite";
import { MAX_UNKNOWN_TOKENS, requireDevice } from "../.tmp-test/device-auth.js";
import { mintToken, revokeToken } from "../.tmp-test/tokens.js";
import { countTrips, queryPlan, recordQueries, testDatabase } from "./helpers/database.mjs";
import { background, fakeLive } from "./helpers/live.mjs";

const { module: { default: worker } } = await runnerImport("./src/index.ts", { configFile: false });
const base = "https://clocked.test";
const ip = "198.51.100.7";
const upgrade = { upgrade: "websocket" };
const session = { sessions: [{ id: "session-1", start_utc: "2026-09-13T09:00:00Z", end_utc: "2026-09-13T10:00:00Z" }] };

// `pending` is the status for an account without approval. The desktop app deletes queued
// project switches on a 403, so the 401s here must stay 401.
// `bare` routes accept a token sent without "Bearer".
const mobile = { ip: ["mobile:", 120], user: ["mobile:user:", 120], pending: 403, bare: true };
const routes = [
  { path: "/desktop/projects", pending: 401 },
  { path: "/mobile/projects", pending: 401 },
  { method: "POST", path: "/desktop/projects/switch", body: { changes: [] }, pending: 401 },
  { path: "/desktop/work", pending: 401, bare: true },
  { method: "POST", path: "/desktop/work", body: { action: "switch", to: "" }, pending: 401, bare: true },
  { path: "/desktop/live", headers: upgrade, user: ["live:", 60], pending: 403 },
  { path: "/mobile/live", headers: upgrade, user: ["live:", 60], pending: 403 },
  { path: "/desktop/me", pending: 403 },
  { path: "/desktop/working-hours", pending: 403, bare: true },
  { path: "/desktop/inactivity", pending: 403, bare: true },
  { path: "/desktop/today", pending: 403, bare: true, ok: 400 },
  { path: "/mobile/sessions", ...mobile },
  { method: "PUT", path: "/mobile/sessions", ...mobile, ok: 405 },
  { method: "DELETE", path: "/mobile/activity", body: {}, ...mobile, ok: 400 },
  { path: "/mobile/manual-session", ...mobile },
  { path: "/mobile/hours", ...mobile },
  { method: "POST", path: "/sessions", body: session, ip: ["sessions:", 300], user: ["sessions:user:", 120], pending: 403, bare: true },
  { method: "POST", path: "/activity", body: { days: [] }, ip: ["activity:", 60], user: ["activity:user:", 120], pending: 403, bare: true },
];
const title = ({ method = "GET", path }) => `${method} ${path}`;

async function fixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  for (const id of ["ann", "new"]) {
    sqlite.exec(`INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt) VALUES('${id}','${id}','${id}@x.test',1,1,1)`);
  }
  sqlite.exec("INSERT INTO user_approval(userId,approvedAt) VALUES('ann','2026-01-01')");
  const live = fakeLive(), ctx = background();
  const env = { DB, LIVE: live.LIVE, REPORT_TZ: "UTC", BETTER_AUTH_URL: base, BETTER_AUTH_SECRET: "device-route-secret-of-at-least-32-characters" };
  const ann = await mintToken(env, "ann", "Laptop"), pending = await mintToken(env, "new", "Laptop"), revoked = await mintToken(env, "ann", "Old");
  await revokeToken(env, "ann", revoked.id);
  const send = async ({ method = "GET", path, body, headers }, authorization, from = ip) => {
    const response = await worker.fetch(new Request(base + path, { method, body: body && JSON.stringify(body), headers: {
      "content-type": "application/json", "cf-connecting-ip": from, ...headers, ...(authorization === undefined ? {} : { authorization }) } }), env, ctx);
    await ctx.settle();
    return response;
  };
  /** Status, body and the headers a client could notice, as one line. */
  const answer = async (...args) => {
    const response = await send(...args);
    const { headers } = response;
    return [response.status, await response.text(), headers.get("content-type"), headers.get("cache-control")].join(" ");
  };
  const limits = () => sqlite.prepare("SELECT key, count FROM rate_limit ORDER BY key").all().map((row) => `${row.key} ${row.count}`);
  const fill = (key, count) => sqlite.prepare("INSERT OR REPLACE INTO rate_limit(key,count,reset_at) VALUES(?,?,?)").run(key, count, Date.now() + 60_000);
  const reset = () => sqlite.exec("DELETE FROM rate_limit");
  return { env, sqlite, ann, pending, revoked, send, answer, limits, fill, reset };
}

const refusal = (status, error) => `${status} ${JSON.stringify({ error })} application/json no-store`;
const unauthorized = refusal(401, "unauthorized");
const waiting = refusal(403, "account pending approval");
const limited = refusal(429, "too many requests");

test("each device route refuses a missing, malformed, unknown, revoked or unapproved token as before", async (t) => {
  const { ann, pending, revoked, send, answer } = await fixture(t);
  for (const route of routes) {
    const name = title(route), { ok = 200 } = route;
    assert.equal((await send(route, "Bearer " + ann.token)).status, ok, name + " valid");
    assert.equal((await send(route, "bearer   " + ann.token)).status, ok, name + " case and spacing");
    const bare = await send(route, ann.token);
    assert.equal(bare.status, route.bare ? ok : 401, name + " without Bearer");
    for (const header of [undefined, "Bearer", "Bearer x", "Basic " + ann.token, "Bearer clk_unknown_token", "Bearer " + ann.token + " extra", "Bearer " + revoked.token]) {
      assert.equal(await answer(route, header), unauthorized, `${name} with ${header}`);
    }
    assert.equal(await answer(route, "Bearer " + pending.token), route.pending === 401 ? unauthorized : waiting, name + " pending");
  }
});

test("each device route limits addresses before it reads the token and accounts before it checks approval", async (t) => {
  const { ann, pending, answer, send, limits, fill, reset } = await fixture(t);
  for (const route of routes) {
    const name = title(route), { ok = 200 } = route;
    reset();
    await send(route, "Bearer " + ann.token);
    assert.deepEqual(limits(), [route.ip && `${route.ip[0]}${ip} 1`, route.user && route.user[0] + "ann 1"].filter(Boolean), name);
    if (route.ip) {
      const [key, max] = route.ip;
      fill(key + ip, max - 1);
      assert.equal((await send(route, "Bearer " + ann.token)).status, ok, name + " at the address limit");
      assert.equal(await answer(route, "Bearer " + ann.token), limited, name + " past the address limit");
      assert.equal(await answer(route), limited, name + " limited before the token is read");
      reset();
    }
    if (route.user) {
      const [key, max] = route.user;
      fill(key + "ann", max - 1);
      assert.equal((await send(route, "Bearer " + ann.token)).status, ok, name + " at the account limit");
      assert.equal(await answer(route, "Bearer " + ann.token), limited, name + " past the account limit");
      fill(key + "new", max);
      assert.equal(await answer(route, "Bearer " + pending.token), limited, name + " limited before approval is checked");
    }
  }
});

test("the address limit and the token lookup share one round trip", async (t) => {
  const { env, ann } = await fixture(t);
  const check = () => requireDevice(new Request(base, { headers: { authorization: "Bearer " + ann.token, "cf-connecting-ip": ip } }), env,
    { ipLimit: { key: "mobile:", max: 120 }, userLimit: { key: "mobile:user:", max: 120 } });
  // The first request also records that the device was seen.
  await check();
  const counts = countTrips(t, env.DB);
  assert.equal((await check()).userId, "ann");
  assert.deepEqual(counts, { trips: 3, together: 2 });
});

test("when the database is down a route with an address limit still answers 429", async (t) => {
  const { env, ann, answer } = await fixture(t);
  t.mock.method(console, "error", () => {});
  t.mock.method(env.DB, "prepare", () => { throw new Error("D1 is down"); });
  for (const route of routes.filter((route) => route.ip)) assert.equal(await answer(route, "Bearer " + ann.token), limited, title(route));
});

test("the old shared token only uploads sessions, and only when it is turned on", async (t) => {
  const { env, sqlite, ann, send, answer } = await fixture(t);
  env.BEARER_TOKEN = "shared-legacy-token";
  const upload = routes.find((route) => route.path === "/sessions"), header = "Bearer " + env.BEARER_TOKEN;
  assert.equal(await answer(upload, header), unauthorized);
  env.ALLOW_LEGACY_BEARER_TOKEN = "true";
  for (const route of routes) assert.equal((await send(route, header)).status, route === upload ? 200 : 401, title(route));
  assert.equal(sqlite.prepare("SELECT user_id FROM sessions").get().user_id, null);
  assert.equal(await answer(upload, "Bearer shared-legacy-wrong"), unauthorized);
  assert.equal((await send(upload, "Bearer " + ann.token)).status, 200);
  assert.equal(sqlite.prepare("SELECT user_id FROM sessions").get().user_id, "ann");
});

test("an unknown token costs one lookup, is limited per address, and never affects a signed-in device", async (t) => {
  const { env, sqlite, ann, pending, revoked, send, answer, limits, fill, reset } = await fixture(t);
  await send(routes[0], "Bearer " + ann.token);
  const queries = recordQueries(t, env.DB);
  for (const route of routes) {
    const name = title(route), stranger = "Bearer clk_unknown_token";
    reset();
    for (const header of [undefined, "Bearer", "Bearer x"]) await answer(route, header);
    if (!route.ip) assert.deepEqual(limits(), [], name + " only counts tokens it had to look up");
    reset();
    queries.length = 0;
    assert.equal(await answer(route, stranger), unauthorized, name);
    assert.deepEqual(queries.map((sql) => /FROM api_token/.test(sql) ? "lookup" : /INTO rate_limit/.test(sql) ? "limit" : sql).sort(),
      ["limit", "lookup"], name);
    if (route.ip) continue;
    const key = "unknown-token:" + ip, { ok = 200 } = route;
    assert.deepEqual(limits(), [key + " 1"], name);
    fill(key, MAX_UNKNOWN_TOKENS - 1);
    assert.equal(await answer(route, stranger), unauthorized, name + " at the limit");
    assert.equal(await answer(route, stranger), limited, name + " past the limit");
    assert.equal(await answer(route, "Bearer " + revoked.token), limited, name + " revoked");
    assert.equal(await answer(route, stranger, "198.51.100.8"), unauthorized, name + " from another address");
    assert.equal((await send(route, "Bearer " + ann.token)).status, ok, name + " signed in at the same address");
    assert.equal(await answer(route, "Bearer " + pending.token), route.pending === 401 ? unauthorized : waiting, name + " pending at the same address");
    assert.equal(await answer(route), unauthorized, name + " without a token");
  }
  const plan = queryPlan(sqlite, queries.find((sql) => /FROM api_token/.test(sql)));
  assert.doesNotMatch(plan, /SCAN/);
  assert.match(plan, /token_hash=\?/);
  assert.match(plan, /\(token=\?\)/);
});
