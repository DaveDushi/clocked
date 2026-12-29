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
  };
  const env = { DB: db };

  const first = await mintToken(env, "user-1", "Laptop one");
  const second = await mintToken(env, "user-1", "Laptop two");

  assert.notEqual(first.id, second.id);
  assert.equal(calls.filter((x) => /^\s*INSERT INTO api_token/.test(x.sql)).length, 2);
  assert.equal(calls.filter((x) => /^\s*DELETE FROM api_token/.test(x.sql)).length, 0);

  assert.equal(await revokeToken(env, "user-1", first.id), true);
  const deletion = calls.find((x) => /^\s*DELETE/.test(x.sql));
  assert.match(deletion.sql, /DELETE FROM api_token/, "the credential goes first");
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
  const { DB, rows } = await legacyFixture(t);
  const owner = { userId: "ana", deviceId: "old" };
  const racing = { DB: interrupt(DB, /^UPDATE api_token/, async () => {
    assert.deepEqual(await tokenOwner({ DB }, "legacy-plaintext"), owner);
  }) };
  assert.deepEqual(await tokenOwner(racing, "legacy-plaintext"), owner);
  const [row, ...others] = rows();
  assert.equal(others.length, 0);
  assert.equal(row.token, "h:" + row.hash);
  assert.deepEqual([row.id, row.name, row.createdAt], ["old", "Existing device", "2026-01-01"]);
  assert.deepEqual(await tokenOwner({ DB }, "legacy-plaintext"), owner);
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
