// Real WebSocket clients against the real Worker entry, Durable Object and D1, all local and temporary.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, pbkdf2Sync, randomBytes } from "node:crypto";
import { cpSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const directory = mkdtempSync(join(tmpdir(), "clocked-live-"));
const config = join(directory, "wrangler.json");
const state = join(directory, "state");
const migrations = join(directory, "migrations");
const cli = resolve(root, "node_modules/wrangler/bin/wrangler.js");
const delay = (ms) => new Promise((done) => setTimeout(done, ms));
const listen = (server) => new Promise((done) => server.listen(0, "127.0.0.1", () => done(server.address().port)));

// Stands in for Apple. Background pushes to the app are kept apart from Lock Screen updates.
const pushes = [], wakes = [];
const apple = createServer(async (req, res) => {
  let body = "";
  for await (const chunk of req) body += chunk;
  (req.headers["apns-push-type"] === "background" ? wakes : pushes).push({ path: req.url, headers: req.headers, aps: JSON.parse(body).aps });
  res.writeHead(200).end();
});
const applePort = await listen(apple);
const probe = createServer();
const port = Number(process.env.CLOCKED_TEST_PORT) || await listen(probe);
if (probe.listening) await new Promise((done) => probe.close(done));
const base = `http://127.0.0.1:${port}`;
const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });

writeFileSync(config, JSON.stringify({
  name: "clocked-live-verification", main: resolve(root, "src/entry.ts"),
  compatibility_date: "2026-07-01", compatibility_flags: ["nodejs_compat"],
  vars: { BETTER_AUTH_URL: base, BETTER_AUTH_SECRET: randomBytes(32).toString("hex"), REPORT_TZ: "UTC", MAIL_FROM: "",
    APNS_KEY: privateKey.export({ type: "pkcs8", format: "pem" }), APNS_KEY_ID: "LOCALKEY00", APNS_TEAM_ID: "LOCALTEAM0",
    APNS_HOST: `http://127.0.0.1:${applePort}` },
  durable_objects: { bindings: [{ name: "LIVE", class_name: "LiveAccount" }] },
  migrations: [{ tag: "v1", new_sqlite_classes: ["LiveAccount"] }],
  d1_databases: [{ binding: "DB", database_name: "clocked", database_id: "00000000-0000-0000-0000-000000000005", migrations_dir: migrations }],
}));
const env = { ...process.env, WRANGLER_SEND_METRICS: "false", CI: "1" };

const password = "local-verification-password";
const salt = randomBytes(16);
const hash = `pbkdf2$100000$${salt.toString("base64")}$${pbkdf2Sync(password, salt, 100000, 32, "sha256").toString("base64")}`;
const devices = {};
const sql = [];
for (const [user, names] of Object.entries({ boss: ["desk"], ann: ["laptop", "phone"], waiting: ["pending"], operator: ["console"] })) {
  const email = user === "operator" ? "ddusi@easytomanage.com" : user + "@example.test"; // the operator is recognised by address
  sql.push(`INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt) VALUES('${user}','${user}','${email}',1,1,1);
    INSERT INTO account(id,accountId,providerId,userId,password,createdAt,updatedAt) VALUES('${user}','${user}','credential','${user}','${hash}',1,1);`);
  if (user !== "waiting") sql.push(`INSERT INTO user_approval(userId,approvedAt) VALUES('${user}',datetime('now'));`);
  for (const name of names) {
    const token = "clk_" + randomBytes(24).toString("base64url"), id = crypto.randomUUID();
    const tokenHash = createHash("sha256").update(token).digest("hex");
    devices[name] = { token, id };
    sql.push(`INSERT INTO api_token(token,token_hash,token_prefix,userId,createdAt,id,name) VALUES('h:${tokenHash}','${tokenHash}','clk_','${user}',datetime('now'),'${id}','${name}');`);
  }
}
sql.push(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES('team','Team','team','{"plan":"team"}',1);
  INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES('m1','boss','team','owner',1),('m2','ann','team','member',1);
  INSERT INTO projects(id,owner_user_id,name,color,created_by,created_at) VALUES('design','ann','Design','#f5a63c','ann',1),('research','ann','Research','#66b7d4','ann',1);
  INSERT INTO project_change(id,user_id,at_ms,project_id,created_at) VALUES('first','ann',1,'design',1);
  INSERT INTO work_change(user_id,at_ms,org) VALUES('ann',2,NULL);`);
// Seeding as a last migration saves a second Wrangler start.
cpSync(resolve(root, "migrations"), migrations, { recursive: true });
writeFileSync(join(migrations, "9999_seed.sql"), sql.join("\n"));
const migrated = spawnSync(process.execPath, [cli, "d1", "migrations", "apply", "clocked", "--local", "--config", config, "--persist-to", state],
  { cwd: directory, encoding: "utf8", env, timeout: 90_000 });
if (migrated.status !== 0) throw new Error(migrated.stdout + migrated.stderr);

let log = "";
const server = spawn(process.execPath, [cli, "dev", "--local", "--ip", "127.0.0.1", "--port", String(port), "--config", config, "--persist-to", state],
  { cwd: directory, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
for (const stream of [server.stdout, server.stderr]) stream.on("data", (data) => { log = (log + data).slice(-16000); });
process.on("exit", () => server.kill());

const bearer = (name) => ({ authorization: "Bearer " + devices[name].token });

/** A raw handshake, because fetch cannot send Upgrade and WebSocket hides the status. */
const upgradeHeaders = () => ({ connection: "Upgrade", upgrade: "websocket",
  "sec-websocket-version": "13", "sec-websocket-key": randomBytes(16).toString("base64") });
function handshake(path, headers) {
  return new Promise((done, fail) => {
    const req = request(base + path, { headers: { ...upgradeHeaders(), ...headers } });
    req.on("upgrade", (res, socket) => { socket.destroy(); done(res.statusCode); });
    req.on("response", (res) => { res.resume(); done(res.statusCode); });
    req.on("error", fail);
    req.end();
  });
}

/**
 * The close code a device is sent. After the object closes a socket the local
 * runtime keeps TCP open for ten seconds, so WebSocket's close event is late.
 */
async function watchClose(name, path) {
  const socket = await new Promise((done, fail) => {
    const req = request(base + path, { headers: { ...upgradeHeaders(), ...bearer(name) } });
    req.on("upgrade", (_res, socket) => done(socket));
    req.on("error", fail);
    req.end();
  });
  let data = Buffer.alloc(0);
  const code = new Promise((done) => socket.on("data", (chunk) => {
    data = Buffer.concat([data, chunk]);
    // Server frames are unmasked and everything sent here is under 126 bytes.
    while (data.length >= 2 && data.length >= 2 + data[1]) {
      if ((data[0] & 15) === 8) { done(data.readUInt16BE(2)); socket.destroy(); return; }
      data = data.subarray(2 + data[1]);
    }
  }));
  socket.on("error", () => {});
  return () => within(name, code, 1000, "close frame");
}
const within = (name, promise, ms, what) =>
  Promise.race([promise, delay(ms).then(() => { throw new Error(`${name}: no ${what} within ${ms} ms`); })]);

async function connect(name, path) {
  const ws = new WebSocket(base.replace("http", "ws") + path, { headers: bearer(name) });
  const messages = [], waiting = [];
  ws.addEventListener("message", ({ data }) => { const next = waiting.shift(); if (next) next(data); else messages.push(data); });
  const closed = new Promise((done) => ws.addEventListener("close", ({ code }) => done(code)));
  await new Promise((done, fail) => { ws.addEventListener("open", done); ws.addEventListener("error", () => fail(new Error(name + " could not connect"))); });
  return {
    ws, messages,
    next: (ms = 1000) => messages.length ? messages.shift() : within(name, new Promise((done) => waiting.push(done)), ms, "message"),
    closed: () => within(name, closed, 2000, "close"),
  };
}
const hint = (...what) => JSON.stringify({ type: "changed", what });
async function send(name, path, body, method = "POST") {
  const response = await fetch(base + path, { method, headers: { ...bearer(name), "content-type": "application/json" }, body: JSON.stringify(body) });
  assert.equal(response.status, 200, await response.clone().text());
  return response.json();
}
async function signIn(email) {
  const response = await fetch(base + "/api/auth/sign-in/email", { method: "POST", headers: { origin: base, "content-type": "application/json" },
    body: JSON.stringify({ email, password }) });
  assert.equal(response.status, 200);
  return response.headers.getSetCookie().map((value) => value.split(";")[0]).join("; ");
}
async function pushed(count) {
  for (let i = 0; i < 100 && pushes.length < count; i++) await delay(20);
  assert.equal(pushes.length, count);
  return pushes[count - 1];
}

try {
  for (let i = 0; ; i++) {
    if (server.exitCode !== null || i > 160) throw new Error("Local Worker did not start");
    if (await fetch(base + "/health").then((r) => r.ok, () => false)) break;
    await delay(250);
  }

  for (const path of ["/desktop/live", "/mobile/live"]) {
    assert.equal((await fetch(base + path, { headers: bearer("laptop") })).status, 426, "plain GET");
    assert.equal(await handshake(path, {}), 401, "no token");
    assert.equal(await handshake(path, { authorization: "Bearer clk_not_a_real_token" }), 401, "bad token");
    assert.equal(await handshake(path, bearer("pending")), 403, "account not approved");
    assert.equal(await handshake(path, bearer("laptop")), 101);
  }

  const laptop = await connect("laptop", "/desktop/live");
  const phone = await connect("phone", "/mobile/live");
  const desk = await connect("desk", "/desktop/live");
  phone.ws.send("ping");
  assert.equal(await phone.next(), "pong");

  // One device's switch reaches the other, and the sender.
  const started = performance.now();
  await send("laptop", "/desktop/projects/switch", { scope: "", projectId: "research" });
  assert.equal(await phone.next(), hint("projects"));
  const elapsed = Math.round(performance.now() - started);
  assert.ok(elapsed < 1000, `hint took ${elapsed} ms`);
  assert.equal(await laptop.next(), hint("projects"));

  // A shift on the phone, with its Lock Screen following the laptop.
  const shiftId = crypto.randomUUID();
  await send("phone", "/mobile/sessions", { action: "start", id: shiftId });
  assert.equal(await laptop.next(), hint("sessions"));
  assert.equal(await phone.next(), hint("sessions"));
  await send("phone", "/mobile/activity", { shiftId, token: "ab".repeat(40), environment: "sandbox" });
  assert.equal((await pushed(1)).headers["apns-priority"], "5");
  // This laptop's clock is an hour slow, and its pick still wins.
  const slow = Date.now() - 3600e3;
  await send("laptop", "/desktop/projects/switch", { scope: "", projectId: "design", atMs: slow, sentAtMs: slow });
  const update = await pushed(2);
  assert.equal(update.path, "/3/device/" + "ab".repeat(40));
  assert.equal(update.headers["apns-priority"], "10");
  assert.deepEqual([update.aps.event, update.aps["content-state"].projectName, update.aps["content-state"].alternateProjectId], ["update", "Design", "research"]);
  assert.equal(await phone.next(), hint("projects"));
  await send("phone", "/mobile/projects/switch", { scope: "", projectId: "research" });
  assert.equal(await phone.next(), hint("projects"));
  await laptop.next(); await laptop.next();
  await delay(1200); // a second push within a second waits for the next one
  assert.equal(pushes.length, 2, "the phone that switched redraws itself");

  // A manager's change reaches the whole team, and nobody was told about ann's own changes.
  assert.deepEqual(desk.messages, []);
  await send("desk", "/desktop/projects", { scope: "team", name: "Client", activate: false });
  for (const client of [desk, laptop, phone]) assert.equal(await client.next(), hint("projects"));

  // Stopping from another device ends the activity.
  await send("laptop", "/mobile/sessions", { action: "stop", id: shiftId });
  assert.equal(await phone.next(), hint("sessions"));
  assert.equal(await laptop.next(), hint("sessions"));
  for (let i = 0; i < 100 && pushes.at(-1).aps.event !== "end"; i++) await delay(20);
  assert.equal(pushes.at(-1).aps.event, "end");
  const stamps = pushes.map((push) => push.aps.timestamp);
  assert.ok(stamps.every((stamp, i) => !i || stamp > stamps[i - 1]), "timestamps increase");

  // A finished computer session reaches the other devices and wakes the phone's closed app, once in twenty minutes.
  await send("phone", "/mobile/push", { token: "cd".repeat(32), environment: "sandbox" });
  const ended = Date.now(), upload = (end_reason, minutes) => send("laptop", "/sessions", { sessions: [{ id: "laptop-session-1", end_reason,
    start_utc: new Date(ended - 3600e3).toISOString(), end_utc: new Date(ended - minutes * 60e3).toISOString() }] });
  await upload("checkpoint", 1);
  await upload("lock", 0);
  assert.equal(await phone.next(), hint("sessions"));
  for (let i = 0; i < 100 && !wakes.length; i++) await delay(20);
  assert.deepEqual([wakes[0].path, wakes[0].headers["apns-topic"], wakes[0].aps],
    ["/3/device/" + "cd".repeat(32), "com.easytomanage.clocked", { "content-available": 1 }]);
  await upload("lock", 0);
  await send("laptop", "/desktop/projects/switch", { scope: "", projectId: "research" });
  assert.equal(await phone.next(), hint("projects"));
  assert.equal(await laptop.next(), hint("projects"), "the laptop hears nothing about its own session");
  await delay(300);
  assert.equal(wakes.length, 1);
  assert.deepEqual([phone.messages, laptop.messages], [[], []]);

  // A new team is announced once, after it has become a team.
  const operator = await connect("console", "/desktop/live");
  const created = await fetch(base + "/api/team/create", { method: "POST", body: JSON.stringify({ name: "Crew" }),
    headers: { cookie: await signIn("ddusi@easytomanage.com"), origin: base, "content-type": "application/json" } });
  assert.equal(created.status, 200, await created.clone().text());
  assert.equal(await operator.next(), hint("projects", "policy"));
  await delay(300);
  assert.deepEqual(operator.messages, []);

  // Two sockets may share a token. Clients send nothing but ping.
  const second = await connect("laptop", "/desktop/live");
  second.ws.send("hello");
  assert.equal(await second.closed(), 1008);
  assert.equal(laptop.ws.readyState, WebSocket.OPEN);

  const laptopClose = await watchClose("laptop", "/desktop/live");
  const phoneClose = await watchClose("phone", "/mobile/live");
  const deskClose = await watchClose("desk", "/desktop/live");

  // Revoking one device closes only its sockets.
  const cookie = await signIn("ann@example.test");
  const revoked = await fetch(base + "/api/tokens/" + devices.laptop.id, { method: "DELETE", headers: { cookie, origin: base } });
  assert.equal(revoked.status, 200);
  assert.equal(await laptopClose(), 4001);
  assert.notEqual(laptop.ws.readyState, WebSocket.OPEN, "every socket of that device");
  assert.equal(await handshake("/desktop/live", bearer("laptop")), 401);
  phone.ws.send("ping");
  assert.equal(await phone.next(), "pong");

  // The oldest sockets make room for the 33rd and 34th.
  const crowd = [];
  for (let i = 0; i < 32; i++) crowd.push(await connect("desk", "/desktop/live"));
  assert.equal(await deskClose(), 4000);
  assert.notEqual(desk.ws.readyState, WebSocket.OPEN);
  assert.ok(crowd.every((client) => client.ws.readyState === WebSocket.OPEN));
  crowd.forEach((client) => client.ws.close());
  assert.deepEqual(await Promise.all(crowd.map((client) => client.closed())), crowd.map(() => 1005), "ordinary closes complete");

  // Signing out on the phone closes its own socket.
  assert.equal((await fetch(base + "/mobile/disconnect", { method: "POST", headers: bearer("phone") })).status, 204);
  assert.equal(await phoneClose(), 4001);
  assert.notEqual(phone.ws.readyState, WebSocket.OPEN);
  for (const { token } of Object.values(devices)) assert.ok(!log.includes(token), "device token in the log");
  for (const token of ["ab".repeat(40), "cd".repeat(32)]) assert.ok(!log.includes(token), "push token in the log");
  console.log(`PASS: live sync through the real Worker entry. Cross-device hint in ${elapsed} ms.`);
} catch (error) {
  console.error(log);
  throw error;
} finally {
  const exited = new Promise((done) => server.once("exit", done));
  server.kill();
  apple.closeAllConnections();
  apple.close();
  await Promise.race([exited, delay(3000)]);
  await delay(300);
  try { rmSync(directory, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch { /* Windows may still hold the temporary database. */ }
}
process.exit(0);
