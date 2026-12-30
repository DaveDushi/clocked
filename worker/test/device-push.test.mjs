import assert from "node:assert/strict";
import { test } from "node:test";
import { runnerImport } from "vite";
import { PhoneWaker, QUIET_MS } from "../.tmp-test/device-push.js";
import { announce } from "../.tmp-test/live.js";
import { mintToken, revokeToken, rotateToken } from "../.tmp-test/tokens.js";
import { recordQueries, testDatabase } from "./helpers/database.mjs";
import { background, fakeApns, fakeLive } from "./helpers/live.mjs";

const { module: { default: worker } } = await runnerImport("./src/index.ts", { configFile: false });
const T0 = Date.parse("2026-10-01T09:00:00Z");
const TOKENS = { phone: "ab".repeat(32), tablet: "cd".repeat(32) };

/** The part of a Durable Object's storage that holds the quiet times. It outlives any PhoneWaker built on it. */
function fakeStorage() {
  const entries = new Map(), writes = [];
  return {
    entries, writes, alarm: null,
    kv: {
      get: (key) => structuredClone(entries.get(key)),
      put(key, value) { writes.push(key); entries.set(key, structuredClone(value)); },
      delete: (key) => entries.delete(key),
      list: ({ prefix }) => [...entries].filter(([key]) => key.startsWith(prefix)).map((entry) => structuredClone(entry)),
    },
    async setAlarm(at) { this.alarm = at; },
  };
}

/** Ann has two phones and a computer. `after(ms)` moves the clock and runs the alarm if it came due. */
async function fixture(t, respond) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  sqlite.exec(`INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt) VALUES('ann','Ann','ann@x.test',1,1,1),('bob','Bob','bob@x.test',1,1,1);
    INSERT INTO user_approval(userId,approvedAt) VALUES('ann','2026-01-01'),('bob','2026-01-01');
    INSERT INTO projects(id,owner_user_id,name,created_by,created_at) VALUES('p1','ann','One','ann',1),('p2','ann','Two','ann',1)`);
  const apns = await fakeApns(t, respond);
  const clock = { now: T0 }, storage = fakeStorage();
  const start = () => new PhoneWaker({ DB, ...apns.env }, storage, () => clock.now);
  const waker = start();
  const live = fakeLive(undefined, (id, except) => waker.wake(id, except)), ctx = background();
  const env = { DB, ...apns.env, LIVE: live.LIVE, REPORT_TZ: "UTC" };
  const devices = {};
  for (const name of ["phone", "tablet", "computer"]) devices[name] = await mintToken(env, "ann", name);
  devices.bob = await mintToken(env, "bob", "iPhone");
  const call = async (name, path, body, method = body === undefined ? "GET" : "POST") => {
    const response = await worker.fetch(new Request("https://x.test" + path, { method, body: body === undefined ? undefined : JSON.stringify(body),
      headers: { authorization: "Bearer " + (devices[name]?.token ?? name), "content-type": "application/json" } }), env, ctx);
    const settled = ctx.settle();
    const result = { status: response.status, body: await response.json().catch(() => null) };
    await settled;
    return result;
  };
  const register = (name, token = TOKENS[name], environment = "production") => call(name, "/mobile/push", { token, environment });
  const rows = () => sqlite.prepare("SELECT device_id, user_id, token, environment FROM device_push ORDER BY token").all().map((row) => ({ ...row }));
  const pushed = () => apns.pushes.splice(0).map((push) => push.path.slice(-2)).sort();
  const after = async (ms, running = waker) => {
    clock.now += ms;
    while (storage.alarm !== null && storage.alarm <= clock.now) { storage.alarm = null; await running.due(); }
  };
  const idle = () => assert.deepEqual([storage.entries.size, storage.alarm], [0, null], "nothing is stored or scheduled");
  return { env, sqlite, apns, live, devices, call, register, rows, pushed, after, idle, storage, start, waker, clock };
}
const pick = (projectId) => ({ scope: "", projectId });
const session = (id, end_reason, end = Date.now()) =>
  ({ sessions: [{ id, start_utc: new Date(end - 3_600_000).toISOString(), end_utc: new Date(end).toISOString(), end_reason }] });

test("a phone stores, replaces and removes its own token", async (t) => {
  const { sqlite, devices, call, register, rows } = await fixture(t);
  const row = (name, token, environment = "production") => ({ device_id: devices[name].id, user_id: name === "bob" ? "bob" : "ann", token, environment });
  assert.deepEqual(await register("phone"), { status: 200, body: { ok: true } });
  assert.deepEqual(rows(), [row("phone", TOKENS.phone)]);
  assert.deepEqual(await register("phone"), { status: 200, body: { ok: true } });
  assert.deepEqual(await register("phone", "ef".repeat(32), "sandbox"), { status: 200, body: { ok: true } });
  assert.deepEqual(rows(), [row("phone", "ef".repeat(32), "sandbox")], "one row for each phone");
  await register("bob", "12".repeat(32));

  for (const bad of [null, [], {}, { token: TOKENS.phone }, { token: "../../x", environment: "sandbox" }, { token: "ab", environment: "sandbox" }, { token: TOKENS.phone, environment: "dev" }]) {
    const { status, body } = await call("phone", "/mobile/push", bad);
    assert.deepEqual([status, typeof body.error], [400, "string"], JSON.stringify(bad));
  }
  assert.equal((await call("phone", "/mobile/push", {}, "PUT")).status, 405);
  assert.equal((await call("phone", "/mobile/push")).status, 405);
  assert.equal((await call("clk_wrong_token", "/mobile/push", {})).status, 401);
  assert.equal(rows().length, 2);

  assert.deepEqual(await call("phone", "/mobile/push", undefined, "DELETE"), { status: 200, body: { ok: true } });
  assert.deepEqual(rows(), [row("bob", "12".repeat(32))]);
  assert.equal((await call("phone", "/mobile/push", undefined, "DELETE")).status, 200, "repeating it is safe");
  sqlite.exec("UPDATE user_approval SET approvedAt=NULL WHERE userId='ann'");
  assert.equal((await register("phone")).status, 403);
});

test("revoking, rotating and disconnecting forget the push token", async (t) => {
  const { env, devices, call, register, rows } = await fixture(t);
  const tokens = () => rows().map((row) => row.token.slice(0, 2));
  await register("phone"); await register("tablet"); await register("bob", "12".repeat(32));
  await revokeToken(env, "ann", devices.phone.id);
  assert.deepEqual(tokens(), ["12", "cd"]);
  await call("tablet", "/mobile/disconnect", {});
  assert.deepEqual(tokens(), ["12"]);
  await rotateToken(env, "bob");
  assert.deepEqual(tokens(), []);
});

test("a change on another device wakes the phones with an empty background push", async (t) => {
  const { apns, call, register, pushed, after } = await fixture(t);
  await register("phone"); await register("tablet");
  await call("computer", "/desktop/projects/switch", pick("p1"));
  assert.equal(apns.pushes.length, 2);
  for (const { headers, body } of apns.pushes) {
    assert.deepEqual(["push-type", "topic", "priority", "expiration"].map((name) => headers["apns-" + name]),
      ["background", "com.easytomanage.clocked", "5", String(T0 / 1000 + 3600)]);
    assert.deepEqual(body, { aps: { "content-available": 1 } });
  }
  assert.deepEqual(pushed(), ["ab", "cd"]);
  await after(QUIET_MS);

  const shift = "aaaaaaaa-0000-4000-8000-000000000001";
  await call("phone", "/mobile/sessions", { action: "start", id: shift });
  assert.deepEqual(pushed(), ["cd"], "the phone that made the change is left alone");
  await call("phone", "/mobile/sessions", { action: "start", id: shift });
  await after(QUIET_MS);
  assert.deepEqual(pushed(), [], "a repeated start changes nothing");
  await call("tablet", "/mobile/projects", { name: "New" });
  assert.deepEqual(pushed(), ["ab"], "a new project becomes the current one");
});

test("only the upload that ends a computer session wakes the phones", async (t) => {
  const { call, register, pushed, after, storage } = await fixture(t);
  await register("phone");
  const upload = async (body) => { assert.equal((await call("computer", "/sessions", body)).status, 200); return pushed(); };
  assert.deepEqual(await upload(session("computer-1", "checkpoint", Date.now() - 60_000)), []);
  assert.deepEqual(storage.writes, [], "a running session writes nothing to the object either");
  const closed = session("computer-1", "lock");
  assert.deepEqual(await upload(closed), ["ab"]);
  await after(QUIET_MS);
  assert.deepEqual(await upload(closed), [], "a retried upload");
  assert.deepEqual(await upload(session("computer-2", "lock", Date.now() - 48 * 3_600_000)), [], "a history sent again");
  await after(QUIET_MS);
  assert.deepEqual(pushed(), []);
});

test("changes that a widget does not show wake nothing", async (t) => {
  const { call, register, pushed } = await fixture(t);
  await register("phone");
  await call("computer", "/desktop/projects/p1", { color: "#000001" }, "PATCH");
  await call("computer", "/desktop/projects/p1", { archived: true }, "PATCH");
  await call("computer", "/desktop/projects", { name: "Later", activate: false });
  assert.deepEqual(pushed(), []);
  await call("computer", "/desktop/projects/switch", pick("p2"));
  assert.deepEqual(pushed(), ["ab"]);
});

test("one push at once, then one for everything in the next twenty minutes", async (t) => {
  const { apns, waker, register, pushed, after, idle, storage } = await fixture(t);
  assert.equal(QUIET_MS, 20 * 60_000);
  await register("phone");
  for (let i = 0; i < 5; i++) await waker.wake("ann", null);
  assert.equal(storage.writes.length, 2, "held once and owed once");
  assert.deepEqual(pushed(), ["ab"]);
  await after(QUIET_MS - 1);
  assert.deepEqual(pushed(), []);
  await after(1);
  assert.deepEqual(pushed(), ["ab"], "the trailing push");
  await waker.wake("ann", null);
  await after(QUIET_MS - 1);
  assert.deepEqual(pushed(), [], "the trailing push starts its own quiet time");
  await after(1);
  assert.deepEqual(pushed(), ["ab"]);
  await after(QUIET_MS);
  assert.deepEqual(pushed(), [], "nothing changed since");
  idle();
  await waker.wake("ann", null);
  assert.equal(apns.pushes.length, 1, "a change after a quiet spell goes out at once");
});

test("a restart forgets neither the quiet time nor the push still owed", async (t) => {
  const { waker, start, register, pushed, after, idle } = await fixture(t);
  await register("phone");
  await waker.wake("ann", null);
  await waker.wake("ann", null);
  assert.deepEqual(pushed(), ["ab"]);
  const restarted = start();
  await restarted.wake("ann", null);
  assert.deepEqual(pushed(), []);
  await after(QUIET_MS, start());
  assert.deepEqual(pushed(), ["ab"]);
  await after(QUIET_MS, start());
  assert.deepEqual(pushed(), []);
  idle();
});

test("a push Apple fails is tried once more after the quiet time, and never again", async (t) => {
  let answers;
  const { sqlite, apns, waker, register, rows, pushed, after, idle } = await fixture(t, () => answers.shift() ?? { status: 503 });
  t.mock.method(console, "error", () => {});
  await register("phone");
  const attempts = async (...replies) => {
    answers = replies;
    await waker.wake("ann", null);
    const counts = [pushed().length];
    for (let i = 0; i < 3; i++) { await after(QUIET_MS); counts.push(pushed().length); }
    idle();
    return counts;
  };
  assert.deepEqual(await attempts({ status: 503 }, { status: 200 }), [1, 1, 0, 0]);
  assert.equal(rows().length, 1);
  assert.deepEqual(await attempts(), [1, 1, 0, 0], "a key Apple always rejects");
  assert.deepEqual(await attempts({ status: 410 }), [1, 0, 0, 0], "a dead token");
  assert.equal(rows().length, 0);

  // The sign-in is read from the database, which can fail before anything is sent.
  await register("phone");
  sqlite.exec("ALTER TABLE settings RENAME TO gone");
  await waker.wake("ann", null);
  assert.equal(apns.pushes.length, 0);
  sqlite.exec("ALTER TABLE gone RENAME TO settings");
  answers = [{ status: 200 }];
  await after(QUIET_MS);
  assert.deepEqual(pushed(), ["ab"]);
});

test("a slow push holds back nobody's hint in a large team", async (t) => {
  const { sqlite, env, devices, register } = await fixture(t);
  await register("phone");
  sqlite.exec(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES('team','Team','team','{"plan":"team"}',1);
    INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES('m-ann','ann','team','owner',1)`);
  for (let i = 0; i < 24; i++) sqlite.exec(`INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt) VALUES('u${i}','','u${i}@x.test',1,1,1);
    INSERT INTO api_token(token,userId,createdAt,id) VALUES('u${i}','u${i}','2026','u${i}'); INSERT INTO user_approval(userId,approvedAt) VALUES('u${i}','2026');
    INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES('m${i}','u${i}','team','member',1)`);
  let release;
  const live = fakeLive(undefined, () => new Promise((done) => { release = done; })), ctx = background();
  announce({ ...env, LIVE: live.LIVE }, ctx, { team: "team" }, ["projects"], { exceptDeviceId: devices.computer.id, wake: "ann" });
  const hinted = () => live.calls.filter((c) => c.what).length;
  for (let i = 0; i < 100 && hinted() < 25; i++) await new Promise((done) => setImmediate(done));
  assert.equal(hinted(), 25);
  assert.equal(live.calls.filter((c) => c.wake).length, 1);
  release();
  await ctx.settle();
});

test("changes that arrive while a push is under way share the trailing one", async (t) => {
  let release, arrive;
  const arrived = new Promise((done) => { arrive = done; }), answer = new Promise((done) => { release = done; });
  const { waker, register, pushed, after } = await fixture(t, () => { arrive(); return answer; });
  await register("phone");
  const first = waker.wake("ann", null);
  await arrived;
  await Promise.all([waker.wake("ann", null), waker.wake("ann", null)]);
  release(); await first;
  assert.deepEqual(pushed(), ["ab"]);
  await after(QUIET_MS);
  assert.deepEqual(pushed(), ["ab"]);
});

test("each phone is throttled alone, and its own changes owe it nothing", async (t) => {
  const { waker, devices, register, pushed, after } = await fixture(t);
  await register("phone"); await register("tablet");
  await waker.wake("ann", devices.phone.id);
  assert.deepEqual(pushed(), ["cd"]);
  await waker.wake("ann", devices.tablet.id);
  assert.deepEqual(pushed(), ["ab"]);
  await waker.wake("ann", devices.tablet.id);
  await after(QUIET_MS);
  assert.deepEqual(pushed(), ["ab"], "only the phone missed a change");
});

test("a phone revoked, removed or without approval gets no push, not even a trailing one", async (t) => {
  const { sqlite, waker, devices, register, pushed, after } = await fixture(t);
  await register("phone"); await register("tablet");
  await waker.wake("ann", null);
  await waker.wake("ann", null);
  assert.deepEqual(pushed(), ["ab", "cd"]);
  sqlite.prepare("DELETE FROM api_token WHERE id=?").run(devices.phone.id);
  await after(QUIET_MS);
  assert.deepEqual(pushed(), ["cd"], "a leftover row is not enough");
  sqlite.exec("UPDATE user_approval SET approvedAt=NULL WHERE userId='ann'");
  await after(QUIET_MS);
  await waker.wake("ann", null);
  assert.deepEqual(pushed(), []);
});

test("a token Apple rejects is forgotten only if it is dead and still current", async (t) => {
  let answer = {};
  const { env, sqlite, apns, register, rows } = await fixture(t, () => answer);
  const errors = [];
  t.mock.method(console, "error", (...args) => errors.push(args.join(" ")));
  const wake = () => new PhoneWaker(env, fakeStorage(), () => T0).wake("ann", null);
  for (const [reply, kept] of [[{ status: 500 }, 1], [{ status: 400, reason: "BadTopic" }, 1], [{ status: 400, reason: "BadDeviceToken" }, 0], [{ status: 410, reason: "Unregistered" }, 0]]) {
    await register("phone");
    answer = reply;
    await wake();
    assert.equal(rows().length, kept, reply.reason);
  }
  await register("phone");
  answer = new Promise((done) => setTimeout(async () => { await register("phone", "ef".repeat(32)); done({ status: 410 }); }, 5));
  await wake();
  assert.equal(rows()[0].token, "ef".repeat(32), "a token uploaded meanwhile survives");
  assert.ok(!errors.join("\n").includes(TOKENS.phone));

  const sent = apns.pushes.length;
  await new PhoneWaker({ ...env, APNS_KEY: undefined }, fakeStorage()).wake("ann", null);
  assert.equal(apns.pushes.length, sent, "no key means no push");
});

test("a slow or failed push neither delays nor fails the request that caused it", async (t) => {
  const { env, devices, register } = await fixture(t);
  await register("phone");
  t.mock.method(console, "error", () => {});
  let release;
  const slow = new Promise((_, fail) => { release = () => fail(new Error("Apple is down")); });
  const live = fakeLive(undefined, () => slow), ctx = background();
  const response = await worker.fetch(new Request("https://x.test/sessions", { method: "POST", body: JSON.stringify(session("computer-1", "lock")),
    headers: { authorization: "Bearer " + devices.computer.token } }), { ...env, LIVE: live.LIVE }, ctx);
  assert.deepEqual([response.status, await response.json()], [200, { ok: true, upserted: 1, accepted: ["computer-1"] }]);
  release();
  await ctx.settle();
  assert.equal(live.take().filter((c) => c.wake).length, 1);
});

test("an account without a push token costs no extra statement", async (t) => {
  const { env, live, call, register } = await fixture(t);
  let next = 0;
  const count = async (work) => { const queries = recordQueries(t, env.DB); await work(); t.mock.restoreAll(); return queries.length; };
  const checkpoint = () => call("computer", "/sessions", session("computer-" + ++next, "checkpoint"));
  const finished = () => call("computer", "/sessions", session("computer-" + ++next, "lock"));
  await checkpoint();
  const [idle, ended] = [await count(checkpoint), await count(finished)];
  assert.equal(ended, idle + 1, "the announcement looks up who to tell");
  assert.deepEqual(live.take().filter((c) => c.wake), []);
  await register("phone");
  assert.equal(await count(checkpoint), idle, "a running session never looks at push tokens");
  await finished();
  const throttled = await count(finished);
  assert.equal(throttled, ended + 1, "a throttled phone costs one read");
  // The only phone's own changes wake nobody.
  live.take();
  await call("phone", "/mobile/projects/switch", pick("p1"));
  assert.deepEqual(live.take().filter((c) => c.wake), []);
});
