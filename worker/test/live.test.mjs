import assert from "node:assert/strict";
import { pbkdf2Sync } from "node:crypto";
import { test } from "node:test";
import { runnerImport } from "vite";
import { announce } from "../.tmp-test/live.js";
import { withSecurityHeaders } from "../.tmp-test/security.js";
import { mintToken, userIdForToken } from "../.tmp-test/tokens.js";
import { testDatabase } from "./helpers/database.mjs";
import { background, fakeLive } from "./helpers/live.mjs";

const { module: { default: worker } } = await runnerImport("./src/index.ts", { configFile: false });
const base = "https://clocked.test";
const password = "live-sync-test-password";
const hash = "pbkdf2$100000$" + Buffer.from("0123456789abcdef").toString("base64") + "$" +
  pbkdf2Sync(password, "0123456789abcdef", 100000, 32, "sha256").toString("base64");

// Sign-in limits are kept in memory for the whole file, so addresses never repeat.
let ip = 0;

async function fixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  for (const id of ["boss", "ann", "bob", "solo"]) {
    sqlite.exec(`INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt) VALUES('${id}','${id}','${id}@x.test',1,1,1);
      INSERT INTO account(id,accountId,providerId,userId,password,createdAt,updatedAt) VALUES('${id}','${id}','credential','${id}','${hash}',1,1);
      INSERT INTO user_approval(userId,approvedAt) VALUES('${id}','2026-01-01');`);
  }
  // Bob has no device, so nothing should ever be sent for him.
  sqlite.exec(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES('team','Team','team','{"plan":"team"}',1);
    INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES('m-boss','boss','team','owner',1),('m-ann','ann','team','member',1),('m-bob','bob','team','member',1);`);
  const live = fakeLive(), ctx = background();
  const env = { DB, LIVE: live.LIVE, REPORT_TZ: "UTC", BETTER_AUTH_URL: base, BETTER_AUTH_SECRET: "live-test-secret-of-at-least-32-characters" };
  const tokens = {};
  for (const id of ["boss", "ann", "solo"]) tokens[id] = await mintToken(env, id, id + " device");
  const cookies = {};
  const send = async (path, { method = "GET", body, raw, headers = {} } = {}) => {
    const text = body === undefined ? raw : JSON.stringify(body);
    const response = await worker.fetch(new Request(base + path, { method, body: text,
      headers: { origin: base, "content-type": "application/json", "x-forwarded-for": `198.18.${++ip >> 8}.${ip & 255}`, ...headers } }), env, ctx);
    await ctx.settle();
    return response;
  };
  const web = async (actor, path, body, method = body === undefined ? "GET" : "POST") => {
    if (!cookies[actor]) {
      const signedIn = await send("/api/auth/sign-in/email", { method: "POST", body: { email: actor + "@x.test", password } });
      assert.equal(signedIn.status, 200);
      cookies[actor] = signedIn.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ");
    }
    return send(path, { method, body, headers: { cookie: cookies[actor] } });
  };
  const app = (actor, path, body, method = body === undefined ? "GET" : "POST", headers = {}) =>
    send(path, { method, body, headers: { authorization: "Bearer " + tokens[actor].token, ...headers } });
  // Hints as "user:parts", sorted, with the request checked first.
  const hints = async (call, status = 200) => {
    live.take();
    const response = await call;
    assert.equal(response.status, status, await response.clone().text());
    return live.take().filter((c) => c.what).map((c) => `${c.user}:${c.what}`).sort();
  };
  return { env, sqlite, live, ctx, tokens, cookies, send, web, app, hints };
}

test("every announced change reaches exactly the accounts it affects", async (t) => {
  const { sqlite, live, cookies, send, web, app, hints } = await fixture(t);
  const team = ["ann:projects", "boss:projects"];
  const policy = ["ann:policy", "boss:policy"];
  const org = "?organizationId=team";

  // Projects
  assert.deepEqual(await hints(app("ann", "/mobile/projects", { scope: "", name: "Own" })), ["ann:projects"]);
  const own = sqlite.prepare("SELECT id FROM projects WHERE name='Own'").get().id;
  assert.deepEqual(await hints(web("ann", "/api/projects/" + own, { color: "#112233" }, "PATCH")), ["ann:projects"]);
  const pick = { id: "pick-1", scope: "", projectId: own };
  assert.deepEqual(await hints(app("ann", "/desktop/projects/switch", pick)), ["ann:projects"]);
  assert.deepEqual(await hints(app("ann", "/desktop/projects/switch", pick)), [], "a retried switch writes nothing");
  assert.deepEqual(await hints(app("ann", "/desktop/projects/switch", { ...pick, id: "pick-2" })), ["ann:projects"], "a repeated pick is stored");
  assert.deepEqual(await hints(web("ann", "/api/projects/enabled", { enabled: true })), ["ann:projects"]);
  assert.deepEqual(await hints(web("boss", "/api/projects", { scope: "team", name: "Shared" })), team);
  const shared = sqlite.prepare("SELECT id FROM projects WHERE name='Shared'").get().id;
  for (const archived of [true, false]) {
    assert.deepEqual(await hints(web("boss", "/api/projects/" + shared, { archived }, "PATCH")), team);
  }
  assert.deepEqual(await hints(web("boss", "/api/team/projects-settings" + org, { membersCanCreateProjects: false })), team);
  assert.deepEqual(await hints(app("ann", "/mobile/projects", { scope: "team", name: "No" }), 403), []);
  assert.deepEqual(await hints(web("boss", "/api/projects/override",
    { scope: "team", startMs: 1, endMs: 2, projectId: shared, targetUserId: "ann" })), ["ann:sessions"]);

  // Policy
  const hours = { schedule: { mode: "disabled" } };
  assert.deepEqual(await hints(web("boss", "/api/tracking", { enabled: true })), ["boss:policy"]);
  assert.deepEqual(await hints(web("boss", "/api/team/working-hours" + org, hours)), policy);
  assert.deepEqual(await hints(web("boss", "/api/team/working-hours" + org + "&userId=ann", hours)), ["ann:policy"]);
  assert.deepEqual(await hints(web("boss", "/api/team/working-hours" + org)), []);
  assert.deepEqual(await hints(web("boss", "/api/team/inactivity" + org, { policy: null })), policy);
  assert.deepEqual(await hints(web("boss", "/api/team/time-policy" + org, { paidLunchMinutes: 0, lunchMinMinutes: 20,
    lunchMaxMinutes: 90, longBreakMinutes: 0, overtime: { mode: "disabled" } })), policy);
  assert.deepEqual(await hints(web("boss", "/api/team/worker-permissions" + org, { permission: "full" })), policy);
  assert.deepEqual(await hints(web("boss", "/api/team/worker-permissions" + org, { permission: "full", tzav8Enabled: true })),
    ["ann:policy,sessions", "boss:policy,sessions"]);

  // Timesheet
  const duty = { start: "2026-09-01", end: "2026-09-02" };
  assert.deepEqual(await hints(web("ann", "/api/tzav8", duty)), ["ann:sessions"]);
  assert.deepEqual(await hints(web("ann", "/api/tzav8", duty)), [], "saving the same dates writes nothing");
  const file = "/api/tzav8/document?start=2026-09-01&end=2026-09-02&kind=callup&name=order";
  const pdf = "%PDF-1.4 test";
  const upload = (content) => send(file, { method: "POST", raw: content, headers: { cookie: cookies.ann, "content-length": String(content.length) } });
  live.take();
  const uploaded = await upload(pdf);
  assert.equal(uploaded.status, 201);
  assert.deepEqual(live.take(), [{ user: "ann", what: ["sessions"] }]);
  assert.deepEqual(await hints(upload("not a document"), 400), []);
  const document = "/api/tzav8/document?id=" + (await uploaded.json()).id;
  assert.deepEqual(await hints(web("boss", document, undefined, "DELETE")), [], "someone else's document");
  assert.deepEqual(await hints(web("ann", document, undefined, "DELETE")), ["ann:sessions"]);
  assert.deepEqual(await hints(web("ann", document, undefined, "DELETE")), [], "already deleted");
  assert.deepEqual(await hints(web("ann", "/api/tzav8", duty, "DELETE")), ["ann:sessions"]);
  const delivery = { recipients: ["r@x.test"], sendTimezone: "Europe/Berlin" };
  assert.deepEqual(await hints(web("boss", "/api/team/settings" + org, delivery)), ["ann:sessions", "boss:sessions"]);
  assert.deepEqual(await hints(web("boss", "/api/team/settings" + org, { ...delivery, sendDay: 3 })), [], "only the timezone matters");
  assert.deepEqual(await hints(web("solo", "/api/settings", delivery)), ["solo:sessions"]);

  // Sessions
  const entry = { date: "2026-09-10", start: "09:00", end: "10:00" };
  assert.deepEqual(await hints(web("ann", "/api/manual-session", entry)), ["ann:sessions"]);
  assert.deepEqual(await hints(app("ann", "/mobile/manual-session", { ...entry, date: "2026-09-11" })), ["ann:sessions"]);
  assert.deepEqual(await hints(web("boss", "/api/team/manual-session" + org + "&userId=ann", { ...entry, date: "2026-09-12" })), ["ann:sessions"]);
  const last = () => sqlite.prepare("SELECT id FROM sessions WHERE start_utc LIKE '2026-09-12%'").get().id;
  assert.deepEqual(await hints(web("boss", "/api/team/manual-session" + org + "&userId=ann", { ...entry, date: "2026-09-12", end: "11:00", id: last() }, "PATCH")), ["ann:sessions"]);
  assert.deepEqual(await hints(web("ann", "/api/manual-session", { id: last() }, "DELETE")), ["ann:sessions"]);
  const id = "aaaaaaaa-0000-4000-8000-000000000001";
  assert.deepEqual(await hints(app("ann", "/mobile/sessions", { action: "start", id })), ["ann:sessions"]);
  assert.deepEqual(await hints(app("ann", "/mobile/sessions", { action: "start", id })), []);
  assert.deepEqual(await hints(app("ann", "/mobile/sessions", { action: "resume", id })), []);
  assert.deepEqual(await hints(app("ann", "/mobile/sessions", { action: "pause", id })), ["ann:sessions"]);
  assert.deepEqual(await hints(app("ann", "/mobile/sessions", { action: "pause", id })), []);
  assert.deepEqual(await hints(app("ann", "/mobile/sessions", { action: "stop", id })), ["ann:sessions"]);
  assert.deepEqual(await hints(app("ann", "/mobile/sessions", { action: "stop", id })), []);
  assert.deepEqual(await hints(app("ann", "/mobile/sessions")), []);
  assert.deepEqual(await hints(app("ann", "/sessions", { sessions: [{ id: "desktop-session-1",
    start_utc: "2026-09-13T09:00:00Z", end_utc: "2026-09-13T10:00:00Z" }] })), [], "an old session is not news");

  // Active team and membership
  const all = ["ann:projects,sessions,policy"];
  assert.deepEqual(await hints(app("ann", "/desktop/work", { action: "switch", to: "" })), all);
  assert.deepEqual(await hints(app("ann", "/desktop/work", { action: "switch", to: "" })), []);
  assert.deepEqual(await hints(web("ann", "/api/work", { action: "switch", to: "team" })), all);
  const move = { action: "preview", from: "team", to: "", date: "2026-09-10", zone: "UTC", leave: true };
  const { revision } = await (await web("ann", "/api/work", move)).json();
  assert.deepEqual(await hints(web("ann", "/api/work", { ...move, action: "apply", revision })), all, "moving hours and leaving");

  sqlite.exec(`INSERT INTO invitation(id,organizationId,email,role,status,inviterId,expiresAt,createdAt)
    VALUES('invite','team','ann@x.test','member','pending','boss','2099-01-01T00:00:00.000Z','2026-01-01T00:00:00.000Z')`);
  const org_ = "/api/auth/organization/";
  assert.deepEqual(await hints(web("ann", org_ + "accept-invitation", { invitationId: "invite" })), ["ann:projects,policy"]);
  const memberId = () => sqlite.prepare("SELECT id FROM member WHERE userId='ann'").get().id;
  assert.deepEqual(await hints(web("boss", org_ + "update-member-role", { memberId: memberId(), role: "admin", organizationId: "team" })), ["ann:projects,policy"]);
  const everyone = ["ann:projects,policy", "boss:projects,policy"];
  assert.deepEqual(await hints(web("boss", org_ + "update", { organizationId: "team", data: { name: "New" } })), everyone);
  assert.deepEqual(await hints(web("ann", org_ + "leave", { organizationId: "team" })), ["ann:projects,policy"]);
  assert.deepEqual(await hints(web("ann", org_ + "leave", { organizationId: "team" }), 400), []);
  sqlite.exec("INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES('m-ann','ann','team','member',1)");
  assert.deepEqual(await hints(web("boss", org_ + "remove-member", { memberIdOrEmail: "ann@x.test", organizationId: "team" })), ["ann:projects,policy"]);
  sqlite.exec("INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES('m-ann','ann','team','member',1)");
  assert.deepEqual(await hints(web("boss", org_ + "delete", { organizationId: "team" })), everyone);

  // A legacy personal workspace becoming a team
  sqlite.exec(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES('own','Own','own','{"plan":"single"}',1);
    INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES('m-solo','solo','own','owner',1)`);
  assert.deepEqual(await hints(web("solo", "/api/team/create", { name: "Studio" })), ["solo:projects,policy"]);
  assert.deepEqual(await hints(web("solo", "/api/team/create", { name: "Studio" })), [], "reusing a team changes nothing");
});

test("the operator creating a team is announced once it is a team", async (t) => {
  const { env, sqlite, hints } = await fixture(t);
  sqlite.exec("UPDATE user SET email='ddusi@easytomanage.com' WHERE id='solo'; UPDATE account SET accountId='solo' WHERE userId='solo'");
  const signIn = await worker.fetch(new Request(base + "/api/auth/sign-in/email", { method: "POST",
    headers: { origin: base, "content-type": "application/json", "x-forwarded-for": "198.51.100.9" },
    body: JSON.stringify({ email: "ddusi@easytomanage.com", password }) }), env);
  assert.equal(signIn.status, 200, "fetch still works without ctx");
  const cookie = signIn.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ");
  const ctx = background();
  const sent = await hints(worker.fetch(new Request(base + "/api/team/create", { method: "POST",
    headers: { origin: base, cookie, "content-type": "application/json" }, body: JSON.stringify({ name: "Crew" }) }), env, ctx)
    .then(async (r) => { await ctx.settle(); return r; }));
  assert.deepEqual(sent, ["solo:projects,policy"]);
  assert.equal(sqlite.prepare("SELECT json_extract(metadata, '$.plan') AS plan FROM organization WHERE name='Crew'").get().plan, "team");
});

test("revoking, rotating, disconnecting and deleting close sockets and forget push tokens", async (t) => {
  const { env, sqlite, live, tokens, web, app } = await fixture(t);
  const activity = (device, user) => sqlite.prepare("INSERT INTO live_activity VALUES(?, 'shift', ?, 'ab', 'sandbox', 1)").run(device, user);
  const devices = () => sqlite.prepare("SELECT device_id FROM live_activity ORDER BY device_id").all().map((r) => r.device_id);
  const closes = () => live.take().filter((c) => "close" in c);
  const phone = await mintToken(env, "ann", "iPhone");
  activity(phone.id, "ann"); activity(tokens.ann.id, "ann"); activity(tokens.boss.id, "boss");

  assert.equal((await web("boss", "/api/tokens/" + phone.id, undefined, "DELETE")).status, 404);
  assert.deepEqual(closes(), []);
  assert.equal(devices().length, 3, "another account cannot touch the phone's activity");
  assert.equal((await web("ann", "/api/tokens/" + phone.id, undefined, "DELETE")).status, 200);
  assert.deepEqual(closes(), [{ user: "ann", close: phone.id }]);
  assert.ok(!devices().includes(phone.id));

  assert.equal((await app("ann", "/mobile/disconnect", {})).status, 204);
  assert.deepEqual(closes(), [{ user: "ann", close: tokens.ann.id }]);
  assert.equal((await app("ann", "/mobile/disconnect", {})).status, 204);
  assert.deepEqual(closes(), []);
  assert.deepEqual(devices(), [tokens.boss.id]);

  assert.equal((await web("boss", "/api/token/regenerate", {})).status, 200);
  assert.deepEqual(closes(), [{ user: "boss", close: null }]);
  assert.deepEqual(devices(), []);
  activity("any", "boss");
  sqlite.exec("CREATE TEMP TRIGGER broken BEFORE DELETE ON live_activity BEGIN SELECT RAISE(ABORT, 'unavailable'); END");
  const errors = t.mock.method(console, "error", () => {});
  assert.equal((await web("boss", "/api/account/delete", { confirm: "DELETE" })).status, 500);
  assert.deepEqual(closes(), []);
  assert.equal(sqlite.prepare("SELECT count(*) AS n FROM api_token WHERE userId='boss'").get().n, 1, "failed deletion keeps the device signed in");
  assert.equal(errors.mock.callCount(), 1);
  assert.deepEqual(devices(), ["any"]);
  sqlite.exec("DROP TRIGGER broken");
  assert.equal((await web("boss", "/api/account/delete", { confirm: "DELETE" })).status, 200);
  assert.deepEqual(devices(), []);
  assert.deepEqual(closes(), [{ user: "boss", close: null }]);
  assert.equal((await web("boss", "/api/account/delete", { confirm: "DELETE" })).status, 200);
  assert.deepEqual(closes(), [], "no devices left, so the object is not called");
});

test("a manager can edit their own time in a second team without gaining access to the first team's hours", async t => {
  const { sqlite, web } = await fixture(t);
  sqlite.exec(`INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES
      ('second','Second','second','{"plan":"team"}',1),('legacy','Personal','legacy','{"plan":"single"}',1);
    INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES
      ('m-second','ann','second','owner',2),('m-legacy','ann','legacy','owner',1);
    INSERT INTO work_change(user_id,at_ms,org) VALUES ('ann',${Date.parse("2025-09-02T00:00:00Z")},'second');
    INSERT INTO sessions(id,user_id,start_utc,end_utc) VALUES
      ('old-session','ann','2025-09-01T08:00:00Z','2025-09-01T09:00:00Z'),
      ('new-session','ann','2025-09-02T08:00:00Z','2025-09-02T09:00:00Z')`);
  const edit = (org, id, date, method = "PATCH") => web("ann", "/api/team/manual-session?organizationId=" + org + "&userId=ann",
    { id, date, start: "08:00", end: "10:00" }, method);
  assert.equal((await edit("second", "new-session", "2025-09-02")).status, 200);
  assert.equal((await edit("second", "old-session", "2025-09-01")).status, 404);
  assert.equal((await edit("team", "old-session", "2025-09-01")).status, 403);
  for (const method of ["POST", "PATCH", "DELETE"]) {
    assert.equal((await edit("legacy", "old-session", "2025-09-01", method)).status, 403);
  }
  assert.equal(sqlite.prepare("SELECT end_utc FROM sessions WHERE id='old-session'").get().end_utc, "2025-09-01T09:00:00Z");
});

test("a sessions deletion failure returns 500 without revoking the account's devices", async t => {
  const { sqlite, live, web, tokens } = await fixture(t);
  sqlite.exec(`INSERT INTO sessions(id,user_id,start_utc,end_utc) VALUES('keep','ann','2026-01-01','2026-01-02');
    CREATE TRIGGER broken BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT, 'failed'); END`);
  t.mock.method(console, "error", () => {});
  const response = await web("ann", "/api/account/delete", { confirm: "DELETE" });
  assert.equal(response.status, 500);
  assert.deepEqual(await response.json(), { error: "internal error" });
  assert.equal(sqlite.prepare("SELECT id FROM api_token WHERE userId='ann'").get().id, tokens.ann.id);
  assert.equal(sqlite.prepare("SELECT id FROM sessions WHERE user_id='ann'").get().id, "keep");
  assert.deepEqual(live.take().filter(c => "close" in c), []);
});

test("an account without approval gets no hints, even by way of its team", async (t) => {
  const { sqlite, live, ctx, env, web, hints } = await fixture(t);
  const rename = (name) => web("boss", "/api/auth/organization/update", { organizationId: "team", data: { name } });
  for (const withdraw of ["UPDATE user_approval SET approvedAt=NULL WHERE userId='ann'", "DELETE FROM user_approval WHERE userId='ann'"]) {
    sqlite.exec(withdraw);
    assert.deepEqual(await hints(rename(withdraw.slice(0, 6))), ["boss:projects,policy"]);
    announce(env, ctx, ["ann"], ["projects"]);
    await ctx.settle();
    assert.deepEqual(live.take(), []);
  }
});

test("sockets close when the old tokens are gone but the new one could not be saved", async (t) => {
  const { sqlite, live, web } = await fixture(t);
  await web("ann", "/api/token");
  sqlite.exec("CREATE TRIGGER full BEFORE INSERT ON api_token BEGIN SELECT RAISE(ABORT, 'full'); END");
  live.take();
  assert.equal((await web("ann", "/api/token/regenerate", {})).status, 500);
  assert.equal(sqlite.prepare("SELECT count(*) AS n FROM api_token WHERE userId='ann'").get().n, 0);
  assert.equal(live.take().filter((c) => c.user === "ann" && "close" in c).length, 1);
});

test("switches from a fast clock keep their order", async (t) => {
  const { sqlite, app } = await fixture(t);
  sqlite.exec("INSERT INTO projects(id,owner_user_id,name,created_by,created_at) VALUES('p1','solo','One','solo',1),('p2','solo','Two','solo',1)");
  const ahead = Date.now() + 60_000;
  // Ids decide ties, so the last switch gets the lowest one.
  for (const [first, last] of [["z1", "a1"], ["z2", "a2"]]) {
    const response = await app("solo", "/desktop/projects/switch", { changes: [
      { id: first, scope: "", projectId: "p1", atMs: ahead }, { id: last, scope: "", projectId: "p2", atMs: ahead + 1 },
    ] });
    assert.equal((await response.json()).activeProjectId, "p2");
  }
});

test("a switch id belongs to the account that used it first", async (t) => {
  const { env, sqlite, app, hints } = await fixture(t);
  const change = (id) => ({ id, scope: "", projectId: null });
  const path = "/desktop/projects/switch";
  assert.deepEqual(await hints(app("ann", path, change("shared-id"))), ["ann:projects"]);
  assert.deepEqual(await hints(app("ann", path, change("shared-id"))), []);
  assert.deepEqual(await hints(app("solo", path, { changes: [change("solo-id"), change("shared-id")] }), 409), []);
  assert.equal(sqlite.prepare("SELECT count(*) AS n FROM project_change WHERE user_id='solo'").get().n, 0);

  // The id is taken after it was checked, by this account's own retry or by another account.
  const { DB } = env;
  sqlite.exec("INSERT INTO projects(id,owner_user_id,name,created_by,created_at) VALUES('solo-project','solo','Solo','solo',1)");
  for (const [user, id, status, project = null] of [
    ["solo", "race-own", 200], ["ann", "race-other", 409], ["solo", "race-changed", 409, "solo-project"],
  ]) {
    env.DB = { ...DB, batch(statements) {
      sqlite.prepare("INSERT INTO project_change(id,user_id,project_id,at_ms,created_at) VALUES(?,?,?,1,1)").run(id, user, project);
      return DB.batch(statements);
    } };
    assert.deepEqual(await hints(app("solo", path, change(id)), status), []);
  }
});

test("live routes check the upgrade, the token and approval, and pass on only the device", async (t) => {
  const { env, sqlite, live, tokens, send, app } = await fixture(t);
  const upgrade = { upgrade: "websocket" };
  for (const path of ["/desktop/live", "/mobile/live"]) {
    assert.equal((await worker.fetch(new Request(base + path), { LIVE: live.LIVE })).status, 426, "checked before the database");
    assert.equal((await send(path, { headers: upgrade })).status, 401);
    assert.equal((await send(path, { headers: { ...upgrade, authorization: "Bearer clk_wrong_token" } })).status, 401);
    live.take();
    assert.equal(await (await app("ann", path, undefined, "GET", { upgrade: "WebSocket" })).text(), "connected");
    assert.deepEqual(live.take(), [{ user: "ann", connect: { Upgrade: "websocket", "x-clocked-device": tokens.ann.id } }]);
  }
  sqlite.exec("DELETE FROM user_approval WHERE userId='ann'");
  assert.equal((await app("ann", "/mobile/live", undefined, "GET", upgrade)).status, 403);
  let status;
  for (let i = 0; i < 61; i++) status = (await app("solo", "/desktop/live", undefined, "GET", upgrade)).status;
  assert.equal(status, 429);
  delete env.LIVE;
  assert.equal((await app("boss", "/desktop/live", undefined, "GET", upgrade)).status, 404);
});

test("device routes keep their own refusal for a wrong token and for an account without approval", async (t) => {
  const { sqlite, send, app } = await fixture(t);
  const session = { sessions: [{ id: "status-session-1", start_utc: new Date(Date.now() - 7_200_000).toISOString(), end_utc: new Date(Date.now() - 3_600_000).toISOString() }] };
  // Desktops drop a pending project switch on 403, so the project and team routes answer 401 instead.
  const routes = [
    ["/desktop/projects", 401], ["/mobile/projects", 401], ["/desktop/work", 401],
    ["/desktop/me", 403], ["/desktop/working-hours", 403], ["/desktop/inactivity", 403],
    ["/desktop/today?since=" + new Date(Date.now() - 3_600_000).toISOString(), 403],
    ["/mobile/sessions", 403], ["/mobile/hours", 403], ["/mobile/manual-session", 403], ["/mobile/activity", 403], ["/mobile/push", 403],
    ["/sessions", 403, session], ["/activity", 403, { days: [] }],
  ];
  const request = (path, body) => app("ann", path, body);
  for (const [path, , body] of routes) {
    const method = body ? "POST" : "GET";
    assert.equal((await send(path, { method, body })).status, 401, path + " without a token");
    assert.equal((await send(path, { method, body, headers: { authorization: "Bearer clk_wrong_token" } })).status, 401, path + " with a wrong token");
    assert.ok(![401, 403].includes((await request(path, body)).status), path + " with approval");
  }
  assert.equal((await request("/sessions", session)).status, 200);
  sqlite.exec("INSERT INTO settings VALUES('user:ann:tracking','off')");
  assert.equal((await request("/sessions", session)).status, 409);
  sqlite.exec("UPDATE user_approval SET approvedAt=NULL WHERE userId='ann'");
  for (const [path, status, body] of routes) assert.equal((await request(path, body)).status, status, path + " while pending");
});

test("an upload that names its day gets that day's total back", async (t) => {
  const { env, sqlite, app } = await fixture(t);
  t.mock.timers.enable({ apis: ["Date"], now: Date.parse("2026-10-01T15:00:00Z") });
  const session = { id: "today-desktop", start_utc: "2026-10-01T09:00:00+00:00", end_utc: "2026-10-01T12:00:00+00:00" };
  sqlite.exec("INSERT INTO sessions(id,user_id,start_utc,end_utc) VALUES('today-phone','ann','2026-10-01T11:00:00.000Z','2026-10-01T13:00:00.000Z')");
  const upload = async (since, sessions = [session]) => {
    const response = await app("ann", "/sessions" + (since === undefined ? "" : "?since=" + encodeURIComponent(since)), { sessions });
    return { status: response.status, body: await response.json() };
  };
  const stored = { ok: true, upserted: 1, accepted: ["today-desktop"] };
  const midnight = "2026-10-01T00:00:00+00:00";
  const { spans } = await (await app("ann", "/desktop/today?since=" + encodeURIComponent(midnight))).json();
  assert.deepEqual(spans, [[Date.parse("2026-10-01T11:00:00Z"), Date.parse("2026-10-01T13:00:00Z")]]);
  const { status, body } = await upload(midnight);
  assert.equal(status, 200);
  assert.deepEqual(body, { ...stored, today: [[Date.parse("2026-10-01T09:00:00Z"), Date.parse("2026-10-01T13:00:00Z")]] });
  assert.deepEqual(body.today, (await (await app("ann", "/desktop/today?since=" + encodeURIComponent(midnight))).json()).spans);
  for (const since of [undefined, "", "today", String(Date.parse(midnight)), "2026-09-29T00:00:00Z", "2026-10-02T00:00:00Z"]) {
    assert.deepEqual(await upload(since), { status: 200, body: stored }, String(since));
  }

  sqlite.exec("DELETE FROM sessions WHERE id='today-desktop'; INSERT INTO session_deletions VALUES('today-desktop','ann','2026')");
  assert.deepEqual((await upload(midnight)).body, { ok: true, upserted: 0, accepted: ["today-desktop"], today: spans });
  assert.equal("today" in (await upload(midnight, [])).body, false);

  const { prepare } = env.DB;
  t.mock.method(env.DB, "prepare", (sql) => {
    if (sql.startsWith("SELECT start_utc, end_utc FROM sessions")) throw new Error("unavailable");
    return prepare(sql);
  });
  const errors = t.mock.method(console, "error", () => {});
  assert.deepEqual(await upload(midnight, [{ ...session, id: "today-second" }]), { status: 200, body: { ...stored, accepted: ["today-second"] } });
  assert.equal(errors.mock.callCount(), 1);
});

test("a finished computer session is announced once, and never to the computer that sent it", async (t) => {
  const { env, live, tokens, app, hints } = await fixture(t);
  const now = Date.now(), hour = 3_600_000;
  const session = (id, end, end_reason, start = end - hour) =>
    ({ id, start_utc: new Date(start).toISOString(), end_utc: new Date(end).toISOString(), end_reason });
  const upload = (...sessions) => hints(app("ann", "/sessions", { sessions }));
  const start = now - 2 * hour;
  assert.deepEqual(await upload(session("computer-1", now - 120_000, "checkpoint", start)), []);
  assert.deepEqual(await upload(session("computer-1", now - 60_000, "checkpoint", start)), [], "a running session uploads every minute");
  const closed = session("computer-1", now, "lock", start);
  live.take();
  assert.equal((await app("ann", "/sessions", { sessions: [closed] })).status, 200);
  assert.deepEqual(live.take(), [{ user: "ann", what: ["sessions"], except: tokens.ann.id }]);
  assert.deepEqual(await upload(closed), [], "a retried upload");
  assert.deepEqual(await upload(session("computer-1", now - 60_000, "lock", start)), ["ann:sessions"], "its end moved");
  assert.deepEqual(await upload(session("computer-old", now - 48 * hour, "lock")), [], "a history sent again");
  assert.deepEqual(await upload(session("computer-2", now, undefined)), ["ann:sessions"], "older desktops gave no reason");
  assert.deepEqual(await upload(session("computer-3", now, "checkpoint"), session("computer-4", now, "idle"), session("computer-5", now, "quit")), ["ann:sessions"]);

  await env.DB.prepare("INSERT INTO session_deletions VALUES('computer-gone','ann','2026')").run();
  assert.deepEqual(await upload(session("computer-gone", now, "lock")), [], "nothing was stored");
  assert.equal((await app("boss", "/sessions", { sessions: [closed] })).status, 409);
  assert.deepEqual(live.take(), [], "someone else's session");
});

test("one uploaded checkpoint costs six D1 round trips", async (t) => {
  const { env, app } = await fixture(t);
  const upload = (id) => app("ann", "/sessions", { sessions: [{ id, start_utc: new Date(Date.now() - 7_200_000).toISOString(), end_utc: new Date().toISOString(), end_reason: "checkpoint" }] });
  assert.equal((await upload("round-trip-1")).status, 200);
  let trips = 0;
  const { prepare, batch } = env.DB;
  // Statements that run inside a batch share its round trip.
  let batching = false;
  env.DB = { ...env.DB, async batch(statements) {
    trips++; batching = true;
    try { return await batch(statements); } finally { batching = false; }
  }, prepare(sql) {
    const statement = prepare(sql);
    for (const name of ["first", "all", "run"]) {
      const call = statement[name].bind(statement);
      statement[name] = (...args) => { if (!batching) trips++; return call(...args); };
    }
    return statement;
  } };
  assert.equal((await upload("round-trip-2")).status, 200);
  assert.equal(trips, 6);
});

test("the account summary matches each account's own permissions, approved or not", async (t) => {
  const { sqlite, web } = await fixture(t);
  const me = async (actor) => (await web(actor, "/api/me")).json();
  sqlite.exec("INSERT INTO settings VALUES('org:team:worker_edit_permission','add_only')");
  const ann = await me("ann");
  assert.deepEqual([ann.editPermission, ann.canEditTimes, ann.canAddTimes, ann.manager, ann.tzav8Enabled], ["add_only", false, true, false, false]);
  assert.deepEqual(ann.managers, [{ name: "boss", email: "boss@x.test" }]);
  assert.deepEqual(ann.work.teams.map((team) => [team.id, team.permission]), [["team", "add_only"]]);
  assert.deepEqual(ann.tracking, { enabled: true, status: "no_device" });
  sqlite.exec("INSERT INTO settings VALUES('org:team:tzav8','1')");
  assert.equal((await me("ann")).tzav8Enabled, true);
  const boss = await me("boss");
  assert.deepEqual([boss.editPermission, boss.manager, boss.managers, boss.tzav8Enabled], ["full", true, [], true]);
  const solo = await me("solo");
  assert.deepEqual([solo.orgs, solo.editPermission, solo.manager, solo.managers, solo.tzav8Enabled], [[], "full", false, [], true]);

  sqlite.exec("DELETE FROM user_approval WHERE userId='ann'");
  const pending = await me("ann");
  assert.deepEqual([pending.user.approved, pending.orgs, pending.work, pending.tracking, pending.managers, pending.tzav8Enabled], [false, [], null, null, [], false]);
  assert.equal(pending.editPermission, "add_only", "read from the membership the summary does not list");
});

test("announce batches accounts and survives a failing one", async (t) => {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  const ids = Array.from({ length: 45 }, (_, i) => "u" + i);
  for (const id of ids) sqlite.exec(`INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt) VALUES('${id}','','${id}@x.test',1,1,1);
    INSERT INTO api_token(token,userId,createdAt,id) VALUES('${id}-a','${id}','2026','${id}-a'),('${id}-b','${id}','2026','${id}-b');
    INSERT INTO user_approval(userId,approvedAt) VALUES('${id}','2026')`);
  let active = 0, peak = 0;
  const told = [], errors = [];
  t.mock.method(console, "error", (...args) => errors.push(args.join(" ")));
  const LIVE = { idFromName: (id) => id, get: (id) => ({ async notify() {
    peak = Math.max(peak, ++active);
    await new Promise((done) => setTimeout(done, 1));
    active--;
    if (id === "u3") throw new Error("object unavailable");
    told.push(id);
  } }) };
  const ctx = background();
  announce({ DB, LIVE }, ctx, [...ids, "nobody"], ["policy"]);
  await ctx.settle();
  assert.equal(told.length, 44);
  assert.equal(peak, 20);
  assert.deepEqual(errors, ["announce failed: object unavailable"]);
  announce({ DB: null, LIVE }, ctx, ["u1"], ["policy"]);
  await ctx.settle();
  assert.equal(errors.length, 2, "a database failure is logged, not thrown");
});

test("upgrade responses keep their socket and other responses still get security headers", () => {
  const upgraded = { status: 101, webSocket: {}, headers: new Headers() };
  assert.equal(withSecurityHeaders(upgraded), upgraded);
  assert.equal(withSecurityHeaders(new Response("ok")).headers.get("x-frame-options"), "DENY");
});

test("last seen is written at once and then at most every ten minutes", async (t) => {
  const { env, sqlite, tokens } = await fixture(t);
  t.mock.timers.enable({ apis: ["Date"], now: Date.parse("2026-10-01T10:00:00Z") });
  const seen = () => sqlite.prepare("SELECT value FROM settings WHERE key=?").get(`device:${tokens.ann.id}:connected`)?.value;
  const use = () => userIdForToken(env, tokens.ann.token);
  assert.equal(seen(), undefined);
  await use();
  assert.equal(seen(), "2026-10-01T10:00:00.000Z");
  t.mock.timers.tick(599_999);
  await use();
  assert.equal(seen(), "2026-10-01T10:00:00.000Z");
  t.mock.timers.tick(1);
  await use();
  assert.equal(seen(), "2026-10-01T10:10:00.000Z");
});

test("every account data response tells caches not to store it", async (t) => {
  const { cookies, send, web, app } = await fixture(t);
  const org = "?organizationId=team";
  for (const path of ["/api/me", "/api/tokens", "/api/hours?period=2026-10", "/api/settings", "/api/work", "/api/tracking",
    "/api/working-hours", "/api/projects", "/api/export", "/api/auth/get-session", "/preview?period=2026-10",
    "/api/team/overview" + org + "&period=2026-10", "/api/team/hours" + org + "&userId=ann&period=2026-10",
    "/api/team/members" + org, "/api/team/settings" + org, "/api/team/time-policy" + org]) {
    const response = await web("boss", path);
    assert.equal(response.status, 200, path);
    assert.match(response.headers.get("cache-control") ?? "", /no-store/, path);
  }
  assert.equal((await app("ann", "/desktop/projects", undefined)).headers.get("cache-control"), "no-store");
  assert.equal((await send("/api/me")).headers.get("cache-control"), "no-store");

  const page = await send("/", { headers: { cookie: cookies.boss } });
  assert.equal(page.headers.get("cache-control"), "no-cache");
  assert.deepEqual(page.headers.getSetCookie(), []);
  assert.equal(await page.text(), await (await send("/")).text(), "the page is the same for every visitor");
});
