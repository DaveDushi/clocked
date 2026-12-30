import assert from "node:assert/strict";
import { test } from "node:test";
import {
  generateToken,
  listTokens,
  mintToken,
  normalizeDeviceName,
  revokeToken,
  rotateToken,
  tokenOwner,
  tokenPrefix,
  userIdForToken,
} from "../.tmp-test/tokens.js";
import { handleMobileDisconnect } from "../.tmp-test/mobile-pair.js";
import { testDatabase } from "./helpers/database.mjs";

test("device names are normalized and unsafe names are rejected", () => {
  assert.equal(normalizeDeviceName("  Personal   laptop  "), "Personal laptop");
  assert.equal(normalizeDeviceName(""), null);
  assert.equal(normalizeDeviceName("bad<name"), null);
  assert.equal(normalizeDeviceName("x".repeat(65)), null);
});

test("minted tokens are unique clk secrets with safe display prefixes", () => {
  const first = generateToken();
  const second = generateToken();
  assert.match(first, /^clk_[A-Za-z0-9_-]{32}$/);
  assert.notEqual(first, second);
  assert.equal(tokenPrefix(first), first.slice(0, 12) + "…");
});

test("minting is additive and revocation targets one device id", async () => {
  const calls = [];
  const db = {
    prepare(sql) {
      return {
        bind(...values) {
          calls.push({ sql, values });
          return {
            async run() { return { meta: { changes: 1 } }; },
          };
        },
      };
    },
    batch: (statements) => Promise.all(statements.map((statement) => statement.run())),
  };
  const env = { DB: db };

  const first = await mintToken(env, "user-1", "Laptop one");
  const second = await mintToken(env, "user-1", "Laptop two");

  assert.notEqual(first.id, second.id);
  assert.equal(calls.filter((x) => /^\s*INSERT INTO api_token/.test(x.sql)).length, 2);
  assert.equal(calls.filter((x) => /^\s*DELETE FROM api_token/.test(x.sql)).length, 0);

  assert.equal(await revokeToken(env, "user-1", first.id), true);
  const deletions = calls.filter((x) => /^\s*DELETE/.test(x.sql));
  const deletion = deletions.find((x) => /^\s*DELETE FROM api_token/.test(x.sql));
  assert.ok(deletions.indexOf(deletion) < deletions.findIndex((x) => /FROM live_activity/.test(x.sql)), "the credential goes before the tidying up");
  assert.match(deletion.sql, /WHERE userId = \? AND id = \?/);
  assert.deepEqual(deletion.values, ["user-1", first.id]);
});

test("the device list tells unused, legacy and recently synced devices apart without exposing secrets", async (t) => {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  sqlite.exec("INSERT INTO user (id,name,email,emailVerified,createdAt,updatedAt) VALUES ('ana','Ana','ana@example.test',1,1,1), ('ben','Ben','ben@example.test',1,1,1)");
  const env = { DB };
  const devices = {};
  for (const name of ["Unused", "Legacy", "Synced"]) devices[name] = await mintToken(env, "ana", name);
  await mintToken(env, "ben", "Someone else's");
  sqlite.prepare("INSERT INTO settings (key,value) VALUES (?, '1')").run("device:" + devices.Legacy.id + ":connected");
  t.mock.timers.enable({ apis: ["Date"], now: Date.parse("2026-10-22T12:00:00Z") });
  assert.equal(await userIdForToken(env, devices.Synced.token), "ana");
  const list = async () => Object.fromEntries((await listTokens(env, "ana")).map((row) => [row.name, row]));
  const rows = await list();
  assert.deepEqual(Object.keys(rows).sort(), ["Legacy", "Synced", "Unused"]);
  assert.deepEqual([rows.Unused.connected, rows.Unused.lastSync], [false, null]);
  assert.deepEqual([rows.Legacy.connected, rows.Legacy.lastSync], [true, null]);
  assert.deepEqual([rows.Synced.connected, rows.Synced.lastSync], [true, "2026-10-22T12:00:00.000Z"]);
  for (const { token } of Object.values(devices)) assert.equal(JSON.stringify(rows).includes(token), false);
  await userIdForToken(env, devices.Legacy.token);
  assert.equal((await list()).Legacy.lastSync, "2026-10-22T12:00:00.000Z", "the next sync replaces the legacy value");
});

/** Runs `act` once, just before the first statement whose SQL matches. */
function interrupt(DB, pattern, act) {
  let pending = act;
  return { ...DB, prepare(sql) {
    const statement = DB.prepare(sql), run = statement.run;
    if (pattern.test(sql)) statement.run = async () => { const now = pending; pending = null; await now?.(); return run.call(statement); };
    return statement;
  } };
}

async function legacyFixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  sqlite.exec(`INSERT INTO user (id,name,email,emailVerified,createdAt,updatedAt) VALUES ('ana','Ana','ana@example.test',1,1,1);
    INSERT INTO api_token (token,userId,createdAt,id) VALUES ('legacy-plaintext','ana','2026-01-01','old')`);
  const rows = () => sqlite.prepare("SELECT id, token, token_hash AS hash, name, createdAt FROM api_token").all();
  const seen = () => sqlite.prepare("SELECT count(*) AS n FROM settings").get().n;
  return { DB, sqlite, rows, seen };
}

test("a legacy token is upgraded in place and simultaneous requests all sign in", async (t) => {
  const { DB, sqlite, rows } = await legacyFixture(t);
  const owner = { userId: "ana", deviceId: "old", approved: false };
  const racing = { DB: interrupt(DB, /^UPDATE api_token/, async () => {
    assert.deepEqual(await tokenOwner({ DB }, "legacy-plaintext"), owner);
  }) };
  assert.deepEqual(await tokenOwner(racing, "legacy-plaintext"), owner);
  const [row, ...others] = rows();
  assert.equal(others.length, 0);
  assert.equal(row.token, "h:" + row.hash);
  assert.deepEqual([row.id, row.name, row.createdAt], ["old", "Existing device", "2026-01-01"]);
  assert.deepEqual(await tokenOwner({ DB }, "legacy-plaintext"), owner);
  sqlite.exec("INSERT INTO user_approval(userId,approvedAt) VALUES('ana','2026-01-01')");
  assert.deepEqual(await tokenOwner({ DB }, "legacy-plaintext"), { ...owner, approved: true });
});

test("a legacy token revoked during its upgrade stays revoked", async (t) => {
  const { DB, rows, seen } = await legacyFixture(t);
  const racing = { DB: interrupt(DB, /^UPDATE api_token/, () => revokeToken({ DB }, "ana", "old")) };
  assert.equal(await tokenOwner(racing, "legacy-plaintext"), null);
  assert.deepEqual(rows(), []);
  assert.equal(seen(), 0, "a token that is gone was not seen");
});

test("revoking and rotating work when the activity table cannot be used", async (t) => {
  const { DB, sqlite, rows } = await legacyFixture(t);
  const errors = [];
  t.mock.method(console, "error", (...args) => errors.push(args.join(" ")));
  sqlite.exec("DROP TABLE live_activity");
  assert.equal(await revokeToken({ DB }, "ana", "old"), true);
  assert.deepEqual(rows(), []);
  const { id } = await mintToken({ DB }, "ana", "Laptop");
  const rotated = await rotateToken({ DB }, "ana");
  assert.deepEqual(rows().map((row) => row.id), [rotated.id]);
  assert.notEqual(rotated.id, id);
  assert.equal(errors.length, 2);
  assert.ok(errors.every((line) => line.startsWith("activity cleanup failed:")));
});

test("a device's last-sync record goes with its token", async (t) => {
  const { DB, sqlite } = await legacyFixture(t);
  const env = { DB };
  sqlite.exec(`INSERT INTO user (id,name,email,emailVerified,createdAt,updatedAt) VALUES ('ben','Ben','ben@example.test',1,1,1);
    INSERT INTO settings (key,value) VALUES ('user:ana:tracking','on')`);
  const seen = () => sqlite.prepare("SELECT key FROM settings WHERE key LIKE 'device:%' ORDER BY key").all().map((row) => row.key);
  const keys = (...devices) => devices.map(({ id }) => `device:${id}:connected`).sort();
  const add = async (user) => {
    const device = await mintToken(env, user, "Laptop");
    await tokenOwner(env, device.token);
    return device;
  };
  const [one, two, phone, ben] = [await add("ana"), await add("ana"), await add("ana"), await add("ben")];
  assert.deepEqual(seen(), keys(one, two, phone, ben));

  assert.equal(await revokeToken(env, "ana", ben.id), false);
  assert.deepEqual(seen(), keys(one, two, phone, ben), "someone else's device is left alone");
  assert.equal(await revokeToken(env, "ana", one.id), true);
  assert.deepEqual(seen(), keys(two, phone, ben));

  const disconnect = (token) => handleMobileDisconnect(new Request("https://clocked.test/mobile/disconnect", {
    method: "POST", headers: { authorization: "Bearer " + token } }), env);
  assert.equal((await disconnect(phone.token)).status, 204);
  assert.deepEqual(seen(), keys(two, ben));
  await tokenOwner(env, "legacy-plaintext");
  sqlite.exec("UPDATE api_token SET token = 'legacy-plaintext', token_hash = NULL WHERE id = 'old'");
  assert.deepEqual(seen(), keys(two, ben, { id: "old" }));
  assert.equal((await disconnect("legacy-plaintext")).status, 204);
  assert.deepEqual(seen(), keys(two, ben), "a token stored before hashing");

  sqlite.exec("CREATE TRIGGER stuck BEFORE DELETE ON api_token BEGIN SELECT RAISE(ABORT, 'unavailable'); END");
  await assert.rejects(revokeToken(env, "ana", two.id), /unavailable/);
  assert.deepEqual(seen(), keys(two, ben), "a failed revoke keeps both rows");
  sqlite.exec("DROP TRIGGER stuck");

  const racing = { DB: interrupt(DB, /^INSERT INTO settings/, () => revokeToken(env, "ana", two.id)) };
  sqlite.exec("DELETE FROM settings WHERE key LIKE 'device:%'");
  await tokenOwner(racing, two.token);
  assert.deepEqual(seen(), [], "a device revoked while its request ran is not recorded again");

  await add("ana");
  await tokenOwner(env, ben.token);
  await rotateToken(env, "ana");
  assert.deepEqual(seen(), keys(ben));
  assert.equal(sqlite.prepare("SELECT count(*) AS n FROM settings WHERE key='user:ana:tracking'").get().n, 1);
});
