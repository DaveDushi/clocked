import assert from "node:assert/strict";
import { test } from "node:test";
import { handleIngest } from "../.tmp-test/ingest.js";
import { recordQueries, testDatabase } from "./helpers/database.mjs";

function recordingEnv() {
  const inserts = [];
  return {
    inserts,
    env: {
      DB: {
        prepare(sql) {
          let args = [];
          return {
            sql,
            bind(...values) {
              args = values;
              return this;
            },
            get args() {
              return args;
            },
            async all() {
              return { results: [] };
            },
          };
        },
        async batch(stmts) {
          inserts.push(...stmts.map((s) => s.args));
        },
      },
    },
  };
}

function ingestRequest(timezone) {
  const start = new Date(Date.now() - 2 * 60 * 60 * 1000);
  const end = new Date(Date.now() - 60 * 60 * 1000);
  return new Request("https://example.test/sessions", {
    method: "POST",
    body: JSON.stringify({
      sessions: [
        {
          id: "11111111-2222-4333-8444-555555555555",
          start_utc: start.toISOString(),
          end_utc: end.toISOString(),
          timezone,
        },
      ],
    }),
  });
}

test("ingest stores a valid session timezone", async () => {
  const { env, inserts } = recordingEnv();
  const res = await handleIngest(ingestRequest("America/New_York"), env, "user-1");
  assert.equal(res.status, 200);
  assert.equal(inserts[0][5], "America/New_York");
});

test("ingest accepts a session with an unknown timezone and stores null", async () => {
  const { env, inserts } = recordingEnv();
  const res = await handleIngest(ingestRequest("Not/AZone"), env, "user-1");
  const body = await res.json();
  assert.equal(res.status, 200);
  assert.deepEqual(body.accepted, ["11111111-2222-4333-8444-555555555555"]);
  assert.equal(inserts[0][5], null);
});

function database(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  const start = new Date(Date.now() - 2 * 60 * 60 * 1000).toISOString();
  const end = new Date(Date.now() - 60 * 60 * 1000).toISOString();
  const upload = async (ids, user = "ana") => {
    const res = await handleIngest(new Request("https://example.test/sessions", {
      method: "POST", body: JSON.stringify({ sessions: ids.map((id) => ({ id, start_utc: start, end_utc: end })) }),
    }), { DB }, user);
    return { status: res.status, ...await res.json() };
  };
  const forget = (id) => sqlite.prepare("INSERT INTO session_deletions(id,user_id,deleted_at) VALUES(?,'ana','2026')").run(id);
  const stored = () => sqlite.prepare("SELECT id, user_id FROM sessions ORDER BY id").all().map((row) => [row.id, row.user_id]);
  return { DB, sqlite, start, end, upload, forget, stored };
}

test("ingest settles deleted ids, leaves other accounts alone and claims unattributed rows", async (t) => {
  const { DB, sqlite, start, end, upload, forget, stored } = database(t);
  const add = sqlite.prepare("INSERT INTO sessions(id,start_utc,end_utc,user_id) VALUES(?,?,?,?)");
  add.run("theirs-1", start, end, "ben");
  add.run("legacy-1", start, end, null);
  forget("deleted-1");
  const many = Array.from({ length: 200 }, (_, i) => "new-" + String(i).padStart(4, "0"));
  const queries = recordQueries(t, DB);
  const result = await upload(["deleted-1", "theirs-1", "legacy-1", ...many]);
  assert.deepEqual(result, { status: 200, ok: true, upserted: 201, accepted: ["deleted-1", "legacy-1", ...many] });
  assert.equal(queries.filter((sql) => sql.startsWith("SELECT")).length, 1);
  assert.deepEqual(stored(), [["legacy-1", "ana"], ...many.map((id) => [id, "ana"]), ["theirs-1", "ben"]]);
  assert.deepEqual(await upload(["deleted-1"]), { status: 200, ok: true, upserted: 0, accepted: ["deleted-1"] });
  assert.deepEqual(await upload(["theirs-1"]), { status: 409, error: "no sessions accepted", accepted: [], upserted: 0 });
});

test("a session deleted while its upload is running stays deleted", async (t) => {
  const { DB, sqlite, upload, forget, stored } = database(t);
  const { batch } = DB;
  DB.batch = (statements) => {
    sqlite.exec("DELETE FROM sessions WHERE id='session-1'");
    forget("session-1");
    return batch(statements);
  };
  const result = await upload(["session-1", "session-2"]);
  assert.deepEqual(result.accepted, ["session-1", "session-2"]);
  assert.deepEqual(stored(), [["session-2", "ana"]]);
});

test("a failed deletion lookup writes nothing", async (t) => {
  const { sqlite, upload, stored } = database(t);
  sqlite.exec("DROP TABLE session_deletions");
  await assert.rejects(upload(["session-1"]), /session_deletions/);
  assert.deepEqual(stored(), []);
});
