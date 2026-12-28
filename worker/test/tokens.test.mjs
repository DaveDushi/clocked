import assert from "node:assert/strict";
import { test } from "node:test";
import {
  generateToken,
  listTokens,
  mintToken,
  normalizeDeviceName,
  revokeToken,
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
  const deletion = calls.at(-1);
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
