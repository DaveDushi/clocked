import assert from "node:assert/strict";
import { test } from "node:test";
import { deleteUserClockedData, handleDataExport } from "../.tmp-test/account-data.js";
import { testDatabase } from "./helpers/database.mjs";
import { background, fakeLive } from "./helpers/live.mjs";

const tables = [
  "api_token", "live_activity", "device_push", "project_change", "project_override", "projects", "tzav8", "tzav8_document",
  "tzav8_part", "mobile_session", "sessions", "user_settings", "settings", "session_deletions", "activity_day",
];

function fixture(t) {
  const { sqlite, DB } = testDatabase();
  t.after(() => sqlite.close());
  const live = fakeLive();
  const snapshot = () => Object.fromEntries(tables.map(table => [table, sqlite.prepare("SELECT * FROM " + table).all()]));
  function seed(id) {
    sqlite.exec(`INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt) VALUES('${id}','${id}','${id}@example.test',1,1,1);
      INSERT INTO api_token(token,id,userId,createdAt) VALUES('token-${id}','${id}','${id}','now');
      INSERT INTO live_activity VALUES('${id}','shift','${id}','ab','sandbox',1);
      INSERT INTO device_push VALUES('${id}','${id}','ab','sandbox',1);
      INSERT INTO projects(id,owner_user_id,name,created_by,created_at) VALUES('${id}','${id}','Project','${id}',1);
      INSERT INTO project_change(id,user_id,at_ms,project_id,created_at) VALUES('${id}','${id}',1,'${id}',1);
      INSERT INTO project_override VALUES('${id}','${id}',NULL,1,2,'${id}','${id}',1);
      INSERT INTO tzav8(user_id,start,end,weekdays) VALUES('${id}','2026-09-01','2026-09-03','12345');
      INSERT INTO tzav8_document VALUES('${id}','${id}','2026-09-01','2026-09-03',NULL,'notice','doc.pdf','application/pdf',1);
      INSERT INTO tzav8_part VALUES('${id}',0,'AA==');
      INSERT INTO mobile_session(id,user_id,start_ms) VALUES('${id}','${id}',1);
      INSERT INTO sessions(id,user_id,start_utc,end_utc) VALUES('${id}','${id}','2026-09-01','2026-09-02');
      INSERT INTO user_settings(userId) VALUES('${id}');
      INSERT INTO settings(key,value) VALUES('user:${id}:sent:2026-09','{}'),('device:${id}:connected','1');
      INSERT INTO session_deletions VALUES('deleted-${id}','${id}','now');
      INSERT INTO activity_day VALUES('${id}','2026-09-01','app','project',60,'now')`);
  }
  seed("alice2");
  const other = snapshot();
  seed("alice");
  return { sqlite, env: { DB, LIVE: live.LIVE }, live, ctx: background(), snapshot, other };
}

test("account deletion removes only the target's data, including document parts", async t => {
  const { env, ctx, live, snapshot, other } = fixture(t);
  await deleteUserClockedData(env, "alice", ctx);
  await ctx.settle();
  assert.deepEqual(snapshot(), other);
  assert.deepEqual(live.take(), [{ user: "alice", close: null }]);
});

test("a failed delete rolls back every table and leaves live connections open", async t => {
  const { sqlite, env, ctx, live, snapshot } = fixture(t);
  const before = snapshot();
  sqlite.exec("CREATE TRIGGER fail BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT, 'sessions unavailable'); END");
  await assert.rejects(deleteUserClockedData(env, "alice", ctx), /sessions unavailable/);
  await ctx.settle();
  assert.deepEqual(snapshot(), before);
  assert.deepEqual(live.take(), []);
});

test("the export includes activity and rejects an incomplete read", async t => {
  const { env } = fixture(t);
  const user = { id: "alice", email: "alice@example.test", emailVerified: true };
  const data = await (await handleDataExport(env, user)).json();
  assert.deepEqual(data.activity, [{ day: "2026-09-01", app: "app", project: "project", secs: 60, updated_at: "now" }]);
  const { prepare } = env.DB;
  t.mock.method(env.DB, "prepare", sql => {
    if (sql.includes("FROM activity_day")) throw new Error("activity unavailable");
    return prepare(sql);
  });
  await assert.rejects(handleDataExport(env, user), /activity unavailable/);
});
