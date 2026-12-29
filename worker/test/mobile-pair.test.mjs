import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { runnerImport } from "vite";
import { makeAuth } from "../.tmp-test/auth-server.js";
import { dashboardResponse } from "../.tmp-test/dashboard.js";
import { handleDesktopExchange, handleDesktopPair, handleMobileDisconnect, handleMobileExchange, handleMobilePair } from "../.tmp-test/mobile-pair.js";
import { MAX_DEVICE_TOKENS, mintToken, userIdForToken } from "../.tmp-test/tokens.js";
import { testDatabase } from "./helpers/database.mjs";

const T0 = Date.parse("2026-09-01T08:00:00Z");
const key = () => randomBytes(32).toString("base64url");
const state = key();
const verifier = key();
const challenge = createHash("sha256").update(verifier).digest("base64url");

function fixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  sqlite.exec(`INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES ('alice', 'Alice', 'alice@example.test', 1, 1, 1);
    INSERT INTO user_approval (userId, approvedAt) VALUES ('alice', '2026-01-01')`);
  const env = { DB };
  const post = (path, body, headers = {}) => new Request("https://clocked.test" + path, {
    method: "POST", headers: { "cf-connecting-ip": "192.0.2.1", ...headers }, body: JSON.stringify(body),
  });
  const f = {
    env, sqlite,
    pair: (body = { state, challenge }, now = T0) => handleMobilePair(post("/api/mobile/pair", body), env, "alice", now),
    exchange: (body, now = T0 + 1000) => handleMobileExchange(post("/mobile/exchange", body), env, now),
    disconnect: (token) => handleMobileDisconnect(post("/mobile/disconnect", {}, token ? { authorization: "Bearer " + token } : {}), env),
    async code() { return new URL((await (await f.pair()).json()).url).searchParams.get("code"); },
    tokens: () => sqlite.prepare("SELECT count(*) AS n FROM api_token").get().n,
  };
  return f;
}

test("a confirmed code and its verifier give a working named device token once", async (t) => {
  const { env, sqlite, pair, exchange } = fixture(t);
  const paired = await pair({ state, challenge, redirect: "https://evil.test" });
  assert.equal(paired.status, 200);
  assert.equal(paired.headers.get("cache-control"), "no-store");
  const { url } = await paired.json();
  assert.match(url, /^com\.easytomanage\.clocked:\/\/signin\?code=[\w-]{43}&state=[\w-]{43}$/);
  const params = new URL(url).searchParams;
  assert.equal(params.get("state"), state);
  const code = params.get("code");
  assert.ok(!JSON.stringify(sqlite.prepare("SELECT * FROM verification").all()).includes(code));

  const exchanged = await exchange({ code, verifier });
  assert.equal(exchanged.status, 200);
  assert.equal(exchanged.headers.get("cache-control"), "no-store");
  const body = await exchanged.json();
  assert.deepEqual(Object.keys(body), ["token", "email", "name"]);
  assert.equal(body.name, "Alice");
  assert.equal(body.email, "alice@example.test");
  assert.equal(await userIdForToken(env, body.token), "alice");
  const stored = sqlite.prepare("SELECT token FROM api_token").get();
  assert.equal(await userIdForToken(env, stored.token), null);
  assert.equal(sqlite.prepare("SELECT name FROM api_token").get().name, "iPhone");
  assert.equal((await exchange({ code, verifier })).status, 400);
});

test("a desktop code returns to the loopback listener and names the computer", async (t) => {
  const { env, sqlite, exchange } = fixture(t);
  const post = (body) => new Request("https://clocked.test/", { method: "POST", headers: { "cf-connecting-ip": "192.0.2.1" }, body: JSON.stringify(body) });
  const pair = (port) => handleDesktopPair(post({ state, challenge, port }), env, "alice", T0);
  const swap = (body) => handleDesktopExchange(post(body), env, T0 + 1000);
  for (const port of [undefined, "49152", 80, 65536, 5000.5, "1@evil.test"]) assert.equal((await pair(port)).status, 400);

  const url = new URL((await (await pair(49152)).json()).url);
  assert.equal(url.origin + url.pathname, "http://127.0.0.1:49152/signin");
  assert.equal(url.searchParams.get("state"), state);
  const code = url.searchParams.get("code");
  assert.equal((await exchange({ code, verifier })).status, 400, "the iPhone endpoint does not accept desktop codes");
  const body = await (await swap({ code, verifier, name: " Alice's  laptop " })).json();
  assert.equal(body.name, "Alice");
  assert.equal(body.email, "alice@example.test");
  assert.equal(await userIdForToken(env, body.token), "alice");
  assert.equal((await swap({ code, verifier })).status, 400);

  const second = new URL((await (await pair(49152)).json()).url).searchParams.get("code");
  assert.equal((await swap({ code: second, verifier, name: "<b>" })).status, 200);
  assert.deepEqual(sqlite.prepare("SELECT name FROM api_token ORDER BY rowid").all().map((r) => r.name), ["Alice's laptop", "Computer"]);
});

test("GET /desktop/me returns only the approved device owner's current identity", async (t) => {
  const { env, sqlite } = fixture(t);
  const { module: worker } = await runnerImport("./src/index.ts", { configFile: false });
  const { token } = await mintToken(env, "alice", "Laptop");
  const me = (authorization) => worker.default.fetch(new Request("https://clocked.test/desktop/me", {
    headers: authorization ? { authorization } : {},
  }), env);
  for (const header of [undefined, token, "Bearer invalid-token"]) {
    assert.equal((await me(header)).status, 401);
  }
  sqlite.exec("UPDATE user SET name = 'Alice Smith' WHERE id = 'alice'");
  const response = await me("Bearer " + token);
  assert.equal(response.status, 200);
  assert.equal(response.headers.get("cache-control"), "no-store");
  assert.deepEqual(await response.json(), { name: "Alice Smith", email: "alice@example.test" });
  sqlite.exec("DELETE FROM user_approval WHERE userId = 'alice'");
  assert.equal((await me("Bearer " + token)).status, 403);
});

test("simultaneous exchanges of one code create one token", async (t) => {
  const { code, exchange, tokens } = fixture(t);
  const value = await code();
  const results = await Promise.all([1, 2, 3].map(() => exchange({ code: value, verifier })));
  assert.deepEqual(results.map((r) => r.status).sort(), [200, 400, 400]);
  assert.equal(tokens(), 1);
});

test("a wrong verifier uses up the code and an expired code fails", async (t) => {
  const { code, exchange, tokens } = fixture(t);
  const first = await code();
  assert.equal((await exchange({ code: first, verifier: key() })).status, 400);
  assert.equal((await exchange({ code: first, verifier })).status, 400);
  assert.equal((await exchange({ code: await code(), verifier }, T0 + 120_000)).status, 400);
  assert.equal(tokens(), 0);
});

test("malformed requests are rejected", async (t) => {
  const { pair, exchange } = fixture(t);
  for (const body of [null, {}, { state }, { state, challenge: challenge + "=" }, { state: state + "&x=1", challenge }]) {
    assert.equal((await pair(body)).status, 400);
  }
  for (const body of [null, {}, { code: key() }, { code: key(), verifier: 1 }, { code: key(), verifier }]) {
    assert.equal((await exchange(body)).status, 400);
  }
});

test("approval and verification are checked again at exchange", async (t) => {
  const { sqlite, code, exchange, tokens } = fixture(t);
  let value = await code();
  sqlite.exec("UPDATE user_approval SET approvedAt = NULL");
  assert.equal((await exchange({ code: value, verifier })).status, 403);
  sqlite.exec("UPDATE user_approval SET approvedAt = '2026-01-01'; UPDATE user SET emailVerified = 0");
  value = await code();
  assert.equal((await exchange({ code: value, verifier })).status, 403);
  assert.equal(tokens(), 0);
});

test("the device limit holds at pairing and at exchange", async (t) => {
  const { env, code, pair, exchange, tokens } = fixture(t);
  const codes = [await code(), await code()];
  for (let i = 1; i < MAX_DEVICE_TOKENS; i++) await mintToken(env, "alice", "Device");
  const results = await Promise.all(codes.map((value) => exchange({ code: value, verifier })));
  assert.deepEqual(results.map((r) => r.status).sort(), [200, 409]);
  assert.equal(tokens(), MAX_DEVICE_TOKENS);
  assert.equal((await pair()).status, 409);
});

test("pairing, exchange and disconnect are rate limited", async (t) => {
  const { pair, exchange, disconnect } = fixture(t);
  const last = async (n, call) => { let r; for (let i = 0; i < n; i++) r = await call(); return r.status; };
  assert.equal(await last(10, pair), 200);
  assert.equal(await last(1, pair), 429);
  assert.equal(await last(30, () => exchange({})), 400);
  assert.equal(await last(1, () => exchange({})), 429);
  assert.equal(await last(30, () => disconnect()), 401);
  assert.equal(await last(1, () => disconnect()), 429);
});

test("disconnect revokes only the token it was sent and can be repeated", async (t) => {
  const { env, sqlite, disconnect } = fixture(t);
  const phone = await mintToken(env, "alice", "iPhone");
  const laptop = await mintToken(env, "alice", "Laptop");
  sqlite.exec("INSERT INTO api_token (token, userId, createdAt, id, name) VALUES ('legacy-token', 'alice', '2026', 'old', 'Old')");
  assert.equal((await disconnect()).status, 401);
  // The stored placeholder for a hashed token is not a credential.
  await disconnect(sqlite.prepare("SELECT token FROM api_token WHERE id = ?").get(laptop.id).token);
  assert.equal((await disconnect(phone.token)).status, 204);
  assert.equal((await disconnect(phone.token)).status, 204);
  assert.equal(await userIdForToken(env, phone.token), null);
  assert.equal(await userIdForToken(env, laptop.token), "alice");
  assert.equal((await disconnect("legacy-token")).status, 204);
  assert.deepEqual(sqlite.prepare("SELECT id FROM api_token").all().map((r) => r.id), [laptop.id]);
});

test("Google and email verification accept the pairing URL as their return address", async (t) => {
  const { env, sqlite } = fixture(t);
  sqlite.exec("UPDATE user SET emailVerified = 0");
  const base = "http://localhost:8787";
  const messages = [];
  const auth = makeAuth({ ...env, BETTER_AUTH_URL: base, BETTER_AUTH_SECRET: "mobile-pair-test-secret-at-least-32-characters",
    GOOGLE_CLIENT_ID: "id", GOOGLE_CLIENT_SECRET: "secret",
    EMAIL_PROVIDER: "cloudflare", MAIL_FROM: "clocked@example.test", EMAIL: { async send(message) { messages.push(message); } } });
  const callbackURL = `/?iphone=1&state=${state}&challenge=${challenge}`;
  const call = (path, body) => auth.handler(new Request(base + "/api/auth/" + path, {
    method: "POST", headers: { origin: base, "content-type": "application/json", "x-forwarded-for": "192.0.2.77" }, body: JSON.stringify(body),
  }));
  const google = await call("sign-in/social", { provider: "google", callbackURL });
  assert.equal(google.status, 200);
  assert.equal(new URL((await google.json()).url).hostname, "accounts.google.com");
  assert.equal((await call("send-verification-email", { email: "alice@example.test", callbackURL })).status, 200);
  const link = messages[0].text.split("\n").find((line) => line.startsWith("http"));
  const landed = await auth.handler(new Request(link));
  assert.equal(landed.status, 302);
  assert.equal(landed.headers.get("location"), callbackURL);
});

async function ui({ search = `?iphone=1&state=${state}&challenge=${challenge}`, user = {}, respond } = {}) {
  const script = (await dashboardResponse().text()).match(/<script>\s*([\s\S]*?)<\/script>/)[1];
  const nodes = new Map();
  const $ = (id) => {
    if (!nodes.has(id)) {
      const classes = new Set(["hidden"]);
      nodes.set(id, { textContent: "", disabled: false, classList: {
        toggle(name, on) { if (on) classes.add(name); else classes.delete(name); },
        add: (name) => classes.add(name), remove: (name) => classes.delete(name), contains: (name) => classes.has(name),
      } });
    }
    return nodes.get(id);
  };
  const f = { $, posts: [], starts: 0, opened: null, signedIn: true, location: { search, href: "" } };
  f.context = {
    URLSearchParams, $, location: f.location, document: { body: $("body") }, meEmail: "",
    show() {}, setMode() {}, openAuth(mode) { f.opened = mode; },
    async acceptPendingInvite() { return true; }, async startWorkspace() { f.starts++; },
    async api(url, init) {
      if (url === "/api/me") return Response.json({ user: { emailVerified: true, approved: true, email: "alice@example.test", ...user } });
      if (url === "/api/auth/get-session") return Response.json(f.signedIn ? { user: {} } : null);
      f.posts.push([url, JSON.parse(init.body)]);
      return respond();
    },
  };
  runInNewContext(script.slice(script.indexOf("async function init("), script.indexOf('if ($("resendVerifyGate"))')), f.context);
  return f;
}
const visible = (f, id) => !f.$(id).classList.contains("hidden");

test("the page names the account and only connects after a click", async () => {
  const url = "com.easytomanage.clocked://signin?code=a&state=b";
  const f = await ui({ respond: () => Response.json({ url }) });
  await f.context.init();
  assert.ok(visible(f, "pairGate"));
  assert.ok(!visible(f, "appMain"));
  assert.equal(f.$("pairAccount").textContent, "alice@example.test");
  assert.deepEqual([f.posts.length, f.starts], [0, 0]);
  await f.$("connectDevice").onclick();
  assert.deepEqual(f.posts, [["/api/mobile/pair", { state, challenge }]]);
  assert.equal(f.$("pairTitle").textContent, "Connect your iPhone?");
  assert.equal(f.location.href, url);
  assert.equal(f.$("pairReturn").href, url);
});

test("the desktop link opens sign-in, then asks to connect this computer", async () => {
  const search = `?desktop=1&port=49152&state=${state}&challenge=${challenge}`;
  const url = "http://127.0.0.1:49152/signin?code=a&state=b";
  const f = await ui({ search, respond: () => Response.json({ url }) });
  f.signedIn = false;
  await f.context.init();
  assert.equal(f.opened, "signin");
  f.signedIn = true;
  await f.context.init();
  assert.ok(visible(f, "pairGate"));
  assert.equal(f.$("pairTitle").textContent, "Connect this computer?");
  await f.$("connectDevice").onclick();
  assert.deepEqual(f.posts, [["/api/desktop/pair", { state, challenge, port: 49152 }]]);
  assert.equal(f.location.href, url);

  const bad = await ui({ search: `?desktop=1&state=${state}&challenge=${challenge}` });
  await bad.context.init();
  assert.equal(bad.$("connectDevice").disabled, true);
});

test("sign-in and the account gates come before the confirmation", async () => {
  const out = await ui();
  out.signedIn = false;
  await out.context.init();
  assert.equal(out.opened, "signin");
  for (const [user, gate] of [[{ emailVerified: false }, "verifyGate"], [{ approved: false }, "approvalGate"]]) {
    const f = await ui({ user });
    await f.context.init();
    assert.ok(visible(f, gate));
    assert.ok(!visible(f, "pairGate"));
  }
});

test("bad links cannot connect, failures allow a retry and normal visits open the workspace", async () => {
  const bad = await ui({ search: "?iphone=1&state=short" });
  await bad.context.init();
  assert.equal(bad.$("connectDevice").disabled, true);
  assert.match(bad.$("pairMsg").textContent, /incomplete/);

  for (const [respond, message] of [[() => Response.json({}, { status: 409 }), /device limit/], [() => { throw new Error("offline"); }, /connection/]]) {
    const f = await ui({ respond });
    await f.context.init();
    await f.$("connectDevice").onclick();
    assert.match(f.$("pairMsg").textContent, message);
    assert.equal(f.$("connectDevice").disabled, false);
    assert.equal(f.location.href, "");
  }
  const normal = await ui({ search: "" });
  await normal.context.init();
  assert.equal(normal.starts, 1);
  assert.ok(!visible(normal, "pairGate"));
});
