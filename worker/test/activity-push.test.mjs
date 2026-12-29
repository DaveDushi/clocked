import assert from "node:assert/strict";
import { verify } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { test } from "node:test";
import { runnerImport } from "vite";
import { ActivityPusher, apnsSignin } from "../.tmp-test/activity-push.js";
import { handleMobileSessions } from "../.tmp-test/mobile-sessions.js";
import { mintToken } from "../.tmp-test/tokens.js";
import { testDatabase } from "./helpers/database.mjs";
import { background, fakeApns, fakeLive } from "./helpers/live.mjs";

const { module: { default: worker } } = await runnerImport("./src/index.ts", { configFile: false });
const T0 = Date.parse("2026-10-01T09:00:00Z");
const SHIFT = "aaaaaaaa-0000-4000-8000-000000000001";
const PUSH_TOKEN = "ab".repeat(40);
const deferred = () => { let resolve; const promise = new Promise((done) => { resolve = done; }); return { promise, resolve }; };

async function fixture(t, respond) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  sqlite.exec(`INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt) VALUES('ann','Ann','ann@x.test',1,1,1),('bob','Bob','bob@x.test',1,1,1);
    INSERT INTO user_approval(userId,approvedAt) VALUES('ann','2026-01-01'),('bob','2026-01-01');
    INSERT INTO projects(id,owner_user_id,name,color,created_by,created_at,archived_at) VALUES
      ('p-zebra','ann','zebra','#445566','ann',1,NULL),('p-design','ann','Design','#f5a63c','ann',1,NULL),
      ('p-old','ann','Archive','#000000','ann',1,1),('p-research','ann','Research','#66b7d4','ann',1,NULL);
    INSERT INTO project_change(id,user_id,at_ms,project_id,created_at) VALUES('c1','ann',1,'p-design',1);`);
  const apns = await fakeApns(t, respond);
  const env = { DB, ...apns.env };
  const phone = await mintToken(env, "ann", "iPhone");
  const clock = { now: T0 };
  const register = (device = phone.id, shift = SHIFT, token = PUSH_TOKEN, user = "ann") =>
    sqlite.prepare("INSERT OR REPLACE INTO live_activity VALUES(?,?,?,?,'sandbox',1)").run(device, shift, user, token);
  const act = async (action, id = SHIFT) => (await (await handleMobileSessions(new Request("https://x.test/mobile/sessions",
    { method: "POST", body: JSON.stringify({ action, id }) }), env, "ann", clock.now)).json()).sessions;
  const rows = () => sqlite.prepare("SELECT device_id, shift_id, token FROM live_activity ORDER BY device_id").all().map((r) => ({ ...r }));
  const waits = [];
  const wait = async (ms) => { waits.push(ms); clock.now += ms; };
  return { env, sqlite, apns, phone, clock, register, act, rows, waits, pusher: new ActivityPusher(env, () => clock.now, wait) };
}

test("one row follows a shift through pause, resume and switch, and the payloads match the app's fixture", async (t) => {
  const { sqlite, apns, clock, register, act, rows, pusher } = await fixture(t);
  await act("start");
  register();
  const step = async (urgent = true) => { await pusher.push("ann", null, urgent); return apns.pushes.at(-1); };

  let push = await step();
  assert.equal(push.path, "/3/device/" + PUSH_TOKEN);
  assert.equal(push.headers["apns-push-type"], "liveactivity");
  assert.equal(push.headers["apns-topic"], "com.easytomanage.clocked.push-type.liveactivity");
  assert.equal(push.headers["apns-priority"], "10");
  assert.deepEqual(push.body.aps["content-state"], {
    current: { id: SHIFT, startMs: T0, endMs: null, needsReview: false }, scope: "",
    projectName: "Design", projectColor: "#f5a63c", alternateProjectId: "p-research", alternateProjectName: "Research",
  });
  assert.equal(push.body.aps["stale-date"], T0 / 1000 + 8 * 3600);

  clock.now += 3_600_000;
  await act("pause");
  assert.equal((await step()).body.aps["content-state"].current.pausedMs, clock.now);
  clock.now += 600_000;
  const resumed = (await act("resume")).find((s) => s.endMs === null).id;
  assert.notEqual(resumed, SHIFT);
  sqlite.prepare("INSERT INTO project_change(id,user_id,at_ms,project_id,created_at) VALUES('c2','ann',?,'p-zebra',?)").run(T0, T0);
  sqlite.exec("UPDATE project_change SET at_ms=0 WHERE id='c1'");
  t.mock.timers.enable({ apis: ["Date"], now: clock.now });
  const update = await step(false);
  assert.equal(update.headers["apns-priority"], "5");
  const { current } = update.body.aps["content-state"];
  assert.deepEqual([current.shiftId, current.shiftStartMs, current.workedMs], [SHIFT, T0, 3_600_000]);
  assert.equal(update.body.aps["stale-date"], T0 / 1000 + 8 * 3600, "breaks do not extend the limit");
  assert.equal(rows().length, 1);

  clock.now += 1_800_000;
  await act("stop", resumed);
  const end = await step(false);
  assert.equal(end.headers["apns-priority"], "10");
  const { aps } = end.body;
  assert.equal(aps.event, "end");
  assert.equal(aps["dismissal-date"], aps.timestamp);
  assert.ok(!("stale-date" in aps));
  assert.equal(aps["content-state"].endedAt, clock.now / 1000 - Date.UTC(2001, 0, 1) / 1000);
  assert.deepEqual(rows(), [], "a delivered end finishes the row");

  // The iPhone tests decode this file. The new interval's id is random, so pin it.
  const pinned = JSON.parse(JSON.stringify({ update: update.body, end: end.body }).replaceAll(resumed, "bbbbbbbb-0000-4000-8000-000000000002"));
  const file = new URL("fixtures/activity-push.json", import.meta.url);
  if (process.env.UPDATE_FIXTURES || !existsSync(file)) writeFileSync(file, JSON.stringify(pinned, null, 2) + "\n");
  assert.deepEqual(JSON.parse(readFileSync(file, "utf8")), pinned);
});

test("overlapping pushes run one at a time, in order, from fresh state", async (t) => {
  const gates = [deferred(), deferred()];
  let active = 0, peak = 0, seen = 0;
  const arrived = deferred();
  const { sqlite, apns, register, act, pusher, phone } = await fixture(t, async () => {
    peak = Math.max(peak, ++active);
    arrived.resolve();
    await gates[seen++]?.promise;
    active--;
  });
  await act("start");
  register();
  const first = pusher.push("ann", null, false);
  await arrived.promise;
  sqlite.exec("UPDATE projects SET name='Second' WHERE id='p-design'");
  const second = pusher.push("ann", phone.id, true);
  sqlite.exec("UPDATE projects SET name='Third' WHERE id='p-design'");
  const third = pusher.push("ann", phone.id, false);
  gates.forEach((gate) => gate.resolve());
  await Promise.all([first, second, third]);
  assert.equal(peak, 1);
  // The phone is not skipped: the send already under way carried state from before its change.
  assert.deepEqual(apns.pushes.map((p) => [p.body.aps["content-state"].projectName, p.headers["apns-priority"]]), [["Design", "5"], ["Third", "10"]]);
  const [a, b] = apns.pushes.map((p) => p.body.aps.timestamp);
  assert.equal(b, a + 1, "later within one second waits to be newer");
});

test("a send never runs ahead of the clock, and requests made while it waits join it", async (t) => {
  const { sqlite, apns, clock, register, act, waits, phone, env, pusher } = await fixture(t);
  await act("start");
  register();
  clock.now += 400;
  await pusher.push("ann", null, true);
  assert.deepEqual(waits, [], "the first push goes out at once");
  const waited = pusher.push("ann", phone.id, true);
  sqlite.exec("UPDATE projects SET name='Later' WHERE id='p-design'");
  await Promise.all([waited, pusher.push("ann", null, false)]);
  assert.deepEqual(waits, [600]);
  assert.deepEqual(apns.pushes.map((p) => p.body.aps.timestamp), [T0 / 1000, T0 / 1000 + 1]);
  assert.equal(apns.pushes[1].body.aps["content-state"].projectName, "Later", "state is read after the wait");
  assert.equal(apns.pushes[1].headers["apns-priority"], "10");
  clock.now += 1000;
  await pusher.push("ann", null, true);
  assert.deepEqual(waits, [600], "nothing to wait for after a second of quiet");

  // The wait happens between sends, so the phone that made both changes is still skipped.
  const tablet = await mintToken(env, "ann", "Second iPhone");
  register(tablet.id, SHIFT, "cd".repeat(40));
  apns.pushes.length = 0;
  await Promise.all([pusher.push("ann", phone.id, true), pusher.push("ann", phone.id, true)]);
  assert.deepEqual(apns.pushes.map((p) => p.path.slice(-2)), ["cd"]);
});

test("a phone revoked, replaced or losing approval while the state is read gets nothing", async (t) => {
  const { env, sqlite, apns, register, act, phone, clock } = await fixture(t);
  await act("start");
  const tablet = await mintToken(env, "ann", "Second iPhone");
  const targets = async (change) => {
    register();
    register(tablet.id, SHIFT, "cd".repeat(40));
    let reads = 0;
    const DB = { ...env.DB, prepare(sql) {
      if (sql.includes("FROM live_activity a") && ++reads === 2) sqlite.exec(change);
      return env.DB.prepare(sql);
    } };
    clock.now += 1000;
    await new ActivityPusher({ ...env, DB }, () => clock.now).push("ann", null, true);
    assert.equal(reads, 2);
    return apns.pushes.splice(0).map((p) => p.path.slice(-2)).sort();
  };
  assert.deepEqual(await targets("SELECT 1"), ["ab", "cd"]);
  assert.deepEqual(await targets(`UPDATE live_activity SET token='${"ef".repeat(40)}' WHERE device_id='${phone.id}'`), ["cd"]);
  assert.deepEqual(await targets(`UPDATE live_activity SET environment='production' WHERE device_id='${phone.id}'`), ["cd"]);
  assert.deepEqual(await targets(`DELETE FROM api_token WHERE id='${phone.id}'`), ["cd"]);
  assert.deepEqual(await targets("UPDATE user_approval SET approvedAt=NULL WHERE userId='ann'"), []);
});

test("the phone that made a change is skipped until another device's change is merged in", async (t) => {
  const { env, apns, register, act, pusher, phone, clock } = await fixture(t);
  const tablet = await mintToken(env, "ann", "Second iPhone");
  await act("start");
  register();
  register(tablet.id, SHIFT, "cd".repeat(40));
  const targets = () => apns.pushes.splice(0).map((p) => p.path.slice(-2)).sort();
  await pusher.push("ann", phone.id, true);
  assert.deepEqual(targets(), ["cd"]);
  clock.now += 1000;
  await Promise.all([pusher.push("ann", phone.id, true), pusher.push("ann", phone.id, true)]);
  assert.deepEqual(targets(), ["cd", "cd"]);
  clock.now += 1000;
  await Promise.all([pusher.push("ann", phone.id, true), pusher.push("ann", tablet.id, true)]);
  assert.deepEqual(targets(), ["ab", "cd", "cd"]);
});

test("a revoked device gets nothing, and rejected tokens are forgotten only if still current", async (t) => {
  let answer = {};
  const { env, sqlite, apns, register, act, rows, pusher } = await fixture(t, () => answer);
  const errors = [];
  t.mock.method(console, "error", (...args) => errors.push(args.join(" ")));
  await act("start");
  register("revoked-device");
  await pusher.push("ann", null, true);
  assert.equal(apns.pushes.length, 0);
  sqlite.exec("DELETE FROM live_activity");

  for (const [reply, kept] of [[{ status: 500 }, 1], [{ status: 400, reason: "BadTopic" }, 1], [{ status: 400, reason: "BadDeviceToken" }, 0], [{ status: 410, reason: "Unregistered" }, 0]]) {
    register();
    answer = reply;
    await pusher.push("ann", null, true);
    assert.equal(rows().length, kept, reply.reason);
  }
  register();
  answer = new Promise((done) => setTimeout(() => { register(undefined, SHIFT, "ef".repeat(40)); done({ status: 410 }); }, 5));
  await pusher.push("ann", null, true);
  assert.equal(rows()[0].token, "ef".repeat(40), "a token uploaded meanwhile survives");
  const secrets = [PUSH_TOKEN, "ef".repeat(40), JSON.parse(sqlite.prepare("SELECT value FROM settings WHERE key='apns:signin'").get().value).jwt];
  for (const secret of secrets) assert.ok(!errors.join("\n").includes(secret));

  const sent = apns.pushes.length;
  await new ActivityPusher({ ...env, APNS_KEY: undefined }).push("ann", null, true);
  assert.equal(apns.pushes.length, sent, "no key means no push");
});

test("an unreachable Apple host does not log the push token or stop later sends", async (t) => {
  const { env, register, act, apns, pusher } = await fixture(t);
  const errors = [];
  t.mock.method(console, "error", (...args) => errors.push(args.join(" ")));
  await act("start");
  register();
  const host = env.APNS_HOST;
  env.APNS_HOST = "http://127.0.0.1:1";
  await pusher.push("ann", null, true);
  assert.equal(errors.length, 1);
  assert.ok(!errors[0].includes(PUSH_TOKEN));
  env.APNS_HOST = host;
  await pusher.push("ann", null, true);
  assert.equal(apns.pushes.length, 1);
});

test("a team member's Lock Screen shows the team's projects, and none after losing the team", async (t) => {
  const { sqlite, apns, register, act, pusher } = await fixture(t);
  sqlite.exec(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES('team','Team','team','{"plan":"team"}',1);
    INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES('m','ann','team','member',1);
    INSERT INTO projects(id,organization_id,name,color,created_by,created_at) VALUES('t1','team','Client','#123456','ann',1)`);
  await act("start");
  register();
  await pusher.push("ann", null, true);
  const { current, ...shown } = apns.pushes[0].body.aps["content-state"];
  assert.ok(current);
  assert.deepEqual(shown, { scope: "team", alternateProjectId: "t1", alternateProjectName: "Client" });
  sqlite.exec("DROP TRIGGER work_end; DELETE FROM member");
  await pusher.push("ann", null, true);
  assert.deepEqual(Object.keys(apns.pushes[1].body.aps["content-state"]), ["current"]);
});

test("a shift past eight hours or without a recording ends", async (t) => {
  const { sqlite, apns, clock, register, act, pusher } = await fixture(t);
  await act("start");
  register();
  clock.now += 9 * 3_600_000;
  await pusher.push("ann", null, false);
  const state = apns.pushes[0].body.aps["content-state"];
  assert.equal(state.endedAt, T0 / 1000 + 8 * 3600 - 978307200);
  assert.equal(state.current.needsReview, true);
  sqlite.exec("DELETE FROM mobile_session");
  register();
  await pusher.push("ann", null, false);
  assert.deepEqual(apns.pushes[1].body.aps["content-state"], { endedAt: clock.now / 1000 - 978307200 });
});

test("one signed token serves every account, is valid ES256, and is renewed after 45 minutes", async (t) => {
  const { env, sqlite, apns, register, act, pusher, clock } = await fixture(t);
  const bob = await mintToken(env, "bob", "iPhone");
  await act("start");
  register();
  register(bob.id, SHIFT, "cd".repeat(40), "bob");
  await Promise.all([pusher.push("ann", null, true), new ActivityPusher(env, () => clock.now).push("bob", null, true)]);
  assert.equal(apns.pushes.length, 2);
  const used = new Set(apns.pushes.map((p) => p.headers.authorization));
  assert.equal(used.size, 1);
  const jwt = [...used][0].replace(/^bearer /, "");
  const [header, claims, signature] = jwt.split(".");
  const decode = (part) => JSON.parse(Buffer.from(part, "base64url"));
  assert.deepEqual(decode(header), { alg: "ES256", kid: env.APNS_KEY_ID });
  assert.deepEqual(decode(claims), { iss: env.APNS_TEAM_ID, iat: T0 / 1000 });
  assert.ok(verify("sha256", Buffer.from(`${header}.${claims}`), { key: apns.publicKey, dsaEncoding: "ieee-p1363" }, Buffer.from(signature, "base64url")));

  const now = T0 / 1000;
  assert.equal(await apnsSignin(env, now + 2699), jwt);
  const renewed = await Promise.all([apnsSignin(env, now + 2700), apnsSignin(env, now + 2700)]);
  assert.notEqual(renewed[0], jwt);
  assert.equal(renewed[0], renewed[1], "simultaneous renewals agree on one token");
  const escaped = { ...env, APNS_KEY: env.APNS_KEY.replaceAll("\n", "\\n"), APNS_KEY_ID: "ROTATED123" };
  assert.equal(decode((await apnsSignin(escaped, now + 2701)).split(".")[0]).kid, "ROTATED123", "a replaced key takes effect at once");
  assert.equal(sqlite.prepare("SELECT count(*) AS n FROM settings WHERE key LIKE 'apns:%'").get().n, 1);
});

test("the phone registers, rotates and removes its own activity, and switches push to its other phones", async (t) => {
  const { env, phone, rows } = await fixture(t);
  const live = fakeLive(), ctx = background();
  env.LIVE = live.LIVE;
  const other = await mintToken(env, "bob", "iPhone");
  const call = async (path, method, body, token = phone.token) => {
    const response = await worker.fetch(new Request("https://x.test" + path, { method, body: JSON.stringify(body),
      headers: { authorization: "Bearer " + token, "content-type": "application/json" } }), env, ctx);
    await ctx.settle();
    return response.status;
  };
  const body = { shiftId: SHIFT, token: PUSH_TOKEN, environment: "production" };
  const pushes = () => live.take().filter((c) => c.push).map((c) => c.push);
  assert.equal(await call("/mobile/activity", "POST", body), 404, "no such shift");
  assert.equal(await call("/mobile/sessions", "POST", { action: "start", id: SHIFT }), 200);
  live.take();
  assert.equal(await call("/mobile/activity", "POST", body, other.token), 404, "not this account's shift");
  assert.equal(await call("/mobile/activity", "POST", body, "clk_wrong_token"), 401);
  assert.equal(await call("/mobile/activity", "PUT", body), 405);
  for (const bad of [null, {}, { ...body, shiftId: "x" }, { ...body, token: "../../x" }, { ...body, environment: "dev" }]) {
    assert.equal(await call("/mobile/activity", "POST", bad), 400);
  }
  assert.deepEqual(rows(), []);
  assert.equal(await call("/mobile/activity", "POST", body), 200);
  assert.deepEqual(pushes(), [{ except: null, urgent: false }], "catches a change made before the upload");
  assert.equal(await call("/mobile/activity", "POST", body), 200);
  assert.deepEqual(pushes(), [], "the same token again is not news");
  assert.equal(await call("/mobile/activity", "POST", { ...body, token: "cd".repeat(40) }), 200);
  assert.deepEqual(rows(), [{ device_id: phone.id, shift_id: SHIFT, token: "cd".repeat(40) }]);
  live.take();

  assert.equal(await call("/mobile/projects/switch", "POST", { projectId: "p-zebra" }), 200);
  assert.deepEqual(pushes(), [{ except: phone.id, urgent: true }]);
  assert.equal(await call("/mobile/projects/p-zebra", "PATCH", { color: "#000001" }), 200);
  assert.deepEqual(pushes(), [{ except: phone.id, urgent: false }]);
  assert.equal(await call("/mobile/projects/p-zebra", "PATCH", { archived: true }), 200);
  assert.deepEqual(pushes(), [{ except: phone.id, urgent: true }]);
  assert.equal(await call("/mobile/sessions", "POST", { action: "pause", id: SHIFT }), 200);
  assert.deepEqual(pushes(), [{ except: phone.id, urgent: true }]);

  assert.equal(await call("/mobile/activity", "DELETE", { shiftId: SHIFT }, other.token), 200);
  assert.equal(rows().length, 1, "only the owner's phone can remove it");
  assert.equal(await call("/mobile/activity", "DELETE", { shiftId: SHIFT }), 200);
  assert.deepEqual(rows(), []);
  assert.equal(await call("/mobile/projects/switch", "POST", { projectId: "p-design" }), 200);
  assert.deepEqual(pushes(), [], "no activity, no push");
});
