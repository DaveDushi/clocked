import assert from "node:assert/strict";
import { test } from "node:test";
import { getEffectiveDelivery, getTeamDelivery, handleDeliverySettings, listDeliveries } from "../.tmp-test/delivery.js";
import { buildAndSendReport, sendScheduledReports } from "../.tmp-test/email.js";
import { sendTeamTimesheets } from "../.tmp-test/team-overview.js";
import { recordQueries, testDatabase } from "./helpers/database.mjs";
import { read } from "xlsx";

const defaults = { day: 1, time: "06:00", timezone: "UTC" };
const chosen = { recipients: ["reports@example.test"], sendDay: 12, sendTime: "09:30", sendTimezone: "Europe/Berlin" };
const personal = { kind: "personal", userId: "solo", email: "solo@example.test" };
const team = { kind: "team", organizationId: "a" };

function fixture(t) {
  const { DB, sqlite } = testDatabase();
  t.after(() => sqlite.close());
  for (const id of ["solo", "worker", "owner", "admin", "otherOwner"]) {
    sqlite.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES (?, ?, ?, 1, 1, 1)")
      .run(id, id, id + "@example.test");
  }
  sqlite.exec(`INSERT INTO organization (id, name, slug, createdAt) VALUES ('a', 'Acme', 'acme', 1), ('b', 'Other', 'other', 1);
    UPDATE organization SET metadata = '{"plan":"team"}';
    INSERT INTO member (id, organizationId, userId, role, createdAt) VALUES
    ('owner-a', 'a', 'owner', 'owner', 1), ('admin-a', 'a', 'admin', 'admin', 2),
    ('worker-a', 'a', 'worker', 'member', 1), ('owner-b', 'b', 'otherOwner', 'owner', 1);`);
  const env = { DB, REPORT_TZ: "UTC" };
  const request = (target, input) => handleDeliverySettings(new Request("https://example.test/api/settings", {
    method: input === undefined ? "GET" : "POST",
    ...(input === undefined ? {} : { body: JSON.stringify(input), headers: { "content-type": "application/json" } }),
  }), env, target);
  return { env, sqlite, request };
}

test("solo delivery defaults to the account email and historical schedule", async (t) => {
  const { env, request } = fixture(t);
  assert.deepEqual(await (await request(personal)).json(), {
    recipients: ["solo@example.test"], sendDay: 1, sendTime: "06:00", sendTimezone: "UTC", managed: false,
  });
  assert.deepEqual(await getEffectiveDelivery(env, { userId: "solo", email: "current@example.test" }), {
    recipients: ["current@example.test"], schedule: defaults, managed: false,
  });
});

test("team attachment format saves, validates, survives schedule edits and resets", async (t) => {
  const { request, sqlite } = fixture(t);
  assert.equal((await (await request(team)).json()).reportFormat, undefined);
  assert.equal((await request(team, { ...chosen, reportFormat: "workbook" })).status, 200);
  assert.equal((await (await request(team)).json()).reportFormat, "workbook");
  await request(team, chosen);
  assert.equal((await (await request(team)).json()).reportFormat, "workbook");
  assert.equal((await request(team, { ...chosen, reportFormat: "xlsx" })).status, 400);
  assert.equal(sqlite.prepare("SELECT report_format FROM org_settings WHERE organizationId='a'").get().report_format, "workbook");
  assert.equal((await request(team, { ...chosen, reportFormat: "per-member" })).status, 200);
  assert.equal((await (await request(team)).json()).reportFormat, undefined);
});

test("saving trims recipients, preserves duplicates, and replaces omitted schedule fields", async (t) => {
  const { request, sqlite } = fixture(t);
  sqlite.exec("INSERT INTO user_settings (userId, track_projects) VALUES ('solo', 1)");
  assert.deepEqual(await (await request(personal, chosen)).json(), { ok: true, ...chosen });
  const response = await request(personal, { recipients: [null, "  a@example.test ", "", 1, "a@example.test", "A@example.test"] });
  assert.deepEqual(await response.json(), {
    ok: true, recipients: ["a@example.test", "a@example.test", "A@example.test"],
    sendDay: 1, sendTime: "06:00", sendTimezone: "UTC",
  });
  assert.equal(sqlite.prepare("SELECT mail_to FROM user_settings WHERE userId = 'solo'").get().mail_to,
    "a@example.test\na@example.test\nA@example.test");
  assert.equal(sqlite.prepare("SELECT track_projects FROM user_settings WHERE userId = 'solo'").get().track_projects, 1);
  assert.deepEqual(await (await request(personal)).json(), {
    recipients: ["a@example.test", "A@example.test"], sendDay: 1, sendTime: "06:00", sendTimezone: "UTC", managed: false,
  });
});

test("delivery saves retain day coercion and trim schedule strings", async (t) => {
  const { request } = fixture(t);
  for (const [sendDay, expected] of [["12", 12], [null, 0], [false, 0], [true, 1], [99, 99]]) {
    const response = await request(personal, { ...chosen, sendDay, sendTime: " 09:30 ", sendTimezone: " Europe/Berlin " });
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), { ok: true, ...chosen, sendDay: expected });
  }
});

test("invalid delivery settings fail in the existing order and leave settings unchanged", async (t) => {
  const { env, request } = fixture(t);
  await request(personal, chosen);
  const cases = [
    [null, "at least one recipient required"],
    [{}, "at least one recipient required"],
    [{ ...chosen, recipients: "a@example.test" }, "at least one recipient required"],
    [{ ...chosen, recipients: Array(21).fill("bad") }, "too many recipients"],
    [{ ...chosen, recipients: ["bad"], sendDay: 29 }, "Enter a valid email address for every recipient."],
    [{ ...chosen, sendDay: 29, sendTime: "bad" }, "invalid send day"],
    [{ ...chosen, sendTime: "24:00", sendTimezone: "bad" }, "invalid send time"],
    [{ ...chosen, sendTimezone: "Unknown/Timezone" }, "Choose a timezone from the list, such as Europe/London."],
  ];
  for (const [body, error] of cases) {
    const response = await request(personal, body);
    assert.equal(response.status, 400);
    assert.deepEqual(await response.json(), { error });
    assert.deepEqual(await (await request(personal)).json(), { ...chosen, managed: false });
  }
  const malformed = await handleDeliverySettings(new Request("https://example.test", { method: "POST", body: "{" }),
    env, personal);
  assert.equal(malformed.status, 400);
  assert.deepEqual(await malformed.json(), { error: "at least one recipient required" });
});

test("team defaults override personal settings and members cannot save personal delivery", async (t) => {
  const { request, env, sqlite } = fixture(t);
  sqlite.exec("INSERT INTO user_settings (userId, mail_to, send_day, send_time, send_timezone) VALUES ('worker', 'old@example.test', 12, '12:00', 'Asia/Tokyo')");
  const worker = { kind: "personal", userId: "worker", email: "worker@example.test" };
  assert.deepEqual(await (await request(worker)).json(), {
    recipients: ["owner@example.test", "admin@example.test"], sendDay: 1, sendTime: "06:00", sendTimezone: "UTC", managed: true,
  });
  assert.deepEqual(await (await request(team)).json(), {
    recipients: [], sendDay: 1, sendTime: "06:00", sendTimezone: "UTC",
    defaultRecipients: ["owner@example.test", "admin@example.test"],
  });
  const forbidden = await request(worker, {});
  assert.equal(forbidden.status, 403);
  assert.deepEqual(await forbidden.json(), { error: "your team manager controls timesheet delivery" });
  await request(team, chosen);
  assert.deepEqual(await (await request(worker)).json(), { ...chosen, managed: true });
  assert.deepEqual(await getTeamDelivery(env, "a"), {
    recipients: ["reports@example.test"], schedule: { day: 12, time: "09:30", timezone: "Europe/Berlin" },
    defaultRecipients: ["owner@example.test", "admin@example.test"],
  });
});

test("team recipients deduplicate managers and fall back to the account when none remain", async (t) => {
  const { env, sqlite } = fixture(t);
  sqlite.exec("INSERT INTO member (id, organizationId, userId, role, createdAt) VALUES ('owner-again', 'a', 'owner', 'admin', 3)");
  assert.deepEqual((await getEffectiveDelivery(env, { userId: "worker", email: "worker@example.test" })).recipients,
    ["owner@example.test", "admin@example.test"]);
  sqlite.exec("DELETE FROM member WHERE userId IN ('owner', 'admin')");
  assert.deepEqual((await getEffectiveDelivery(env, { userId: "worker", email: "worker@example.test" })).recipients,
    ["worker@example.test"]);
});

test("invalid stored fields default independently and comma-separated recipients remain supported", async (t) => {
  const { env, sqlite } = fixture(t);
  sqlite.exec(`INSERT INTO user_settings (userId, mail_to, send_day, send_time, send_timezone)
    VALUES ('solo', 'a@example.test, b@example.test\na@example.test', 29, '09:30', 'Invalid/Timezone')`);
  assert.deepEqual(await getEffectiveDelivery(env, personal), {
    recipients: ["a@example.test", "b@example.test"],
    schedule: { day: 1, time: "09:30", timezone: "UTC" }, managed: false,
  });
});

test("individual and bulk delivery choose the earliest membership including tied dates", async (t) => {
  const { env, request, sqlite } = fixture(t);
  await request(team, chosen);
  await request({ kind: "team", organizationId: "b" }, {
    recipients: ["other@example.test"], sendDay: 99, sendTime: "08:00", sendTimezone: "Asia/Tokyo",
  });
  sqlite.exec("INSERT INTO member (id, organizationId, userId, role, createdAt) VALUES ('aa', 'b', 'worker', 'member', 1)");
  const expected = {
    recipients: ["other@example.test"],
    schedule: { day: 99, time: "08:00", timezone: "Asia/Tokyo" }, managed: true,
  };
  assert.deepEqual(await getEffectiveDelivery(env, { userId: "worker", email: "worker@example.test" }), expected);
  assert.deepEqual((await listDeliveries(env)).find((delivery) => delivery.id === "worker"), {
    id: "worker", email: "worker@example.test", teamOrganizationId: "b", ...expected,
  });
});

for (const [target, table, column, id] of [[personal, "user_settings", "userId", "solo"], [team, "org_settings", "organizationId", "a"]]) {
  test(`${target.kind} delivery saves leave every field unchanged when the database rejects the schedule`, async (t) => {
    const { request, sqlite } = fixture(t);
    await request(target, chosen);
    sqlite.exec(`CREATE TRIGGER reject_schedule BEFORE UPDATE OF send_time ON ${table}
      BEGIN SELECT RAISE(ABORT, 'schedule rejected'); END`);
    await assert.rejects(request(target, {
      recipients: ["changed@example.test"], sendDay: 0, sendTime: "12:00", sendTimezone: "Asia/Tokyo",
    }), /schedule rejected/);
    assert.deepEqual(await (await request(target)).json(), {
      ...chosen, ...(target.kind === "team" ? { defaultRecipients: ["owner@example.test", "admin@example.test"] } : { managed: false }),
    });
    assert.equal(sqlite.prepare(`SELECT mail_to FROM ${table} WHERE ${column} = ?`).get(id).mail_to, "reports@example.test");
  });
}

test("scheduled and forced sends use the same effective delivery and report timezone", async (t) => {
  const { env, request, sqlite } = fixture(t);
  await request(personal, { recipients: ["reports@example.test"], sendDay: 1, sendTime: "09:00", sendTimezone: "Asia/Tokyo" });
  sqlite.exec("INSERT INTO sessions (id, user_id, start_utc, end_utc) VALUES ('solo-session', 'solo', '2026-09-01T00:00:00Z', '2026-09-01T01:00:00Z')");
  const messages = [];
  Object.assign(env, { MAIL_FROM: "reports@example.test", EMAIL_PROVIDER: "cloudflare", EMAIL: { async send(message) {
    messages.push(message);
    return { messageId: "id" };
  } } });
  await sendScheduledReports(env, new Date("2026-10-01T00:00:00Z"));
  assert.equal(messages.length, 1);
  const delivery = await getEffectiveDelivery(env, personal);
  const sent = await buildAndSendReport(env, "2026-09", {
    force: true, userId: "solo", to: delivery.recipients, timezone: delivery.schedule.timezone,
  });
  assert.equal(sent.ok, true);
  assert.equal(messages.length, 2);
  for (const message of messages) {
    assert.deepEqual(message.to, ["reports@example.test"]);
    assert.equal(message.attachments[0].filename, "clocked-2026-09.csv");
    assert.match(Buffer.from(message.attachments[0].content).toString("utf8"), /September 1, 2026",09:00,10:00/);
  }
  await sendScheduledReports(env, new Date("2026-10-01T00:00:00Z"));
  assert.equal(messages.length, 2);
});

test("saved team recipients both reach Cloudflare for team, personal and scheduled sends", async (t) => {
  const { env, request, sqlite } = fixture(t);
  const saved = await request(team, {
    recipients: ["payroll@example.test", "AbrahamK@example.test"],
    sendDay: 1, sendTime: "06:00", sendTimezone: "UTC",
  });
  assert.equal(saved.status, 200);
  assert.deepEqual((await (await request(team)).json()).recipients,
    ["payroll@example.test", "AbrahamK@example.test"]);
  sqlite.exec("INSERT INTO sessions (id, user_id, start_utc, end_utc) VALUES ('worker-session', 'worker', '2026-09-01T09:00:00Z', '2026-09-01T17:00:00Z')");
  const messages = [];
  Object.assign(env, { MAIL_FROM: "reports@example.test", EMAIL_PROVIDER: "cloudflare", EMAIL: { async send(message) {
    messages.push(message);
    return { messageId: "id" };
  } } });

  const teamSent = await sendTeamTimesheets(env, "a", "2026-09", ["worker"]);
  assert.equal(teamSent.ok, true);
  assert.deepEqual(teamSent.results, [{ userId: "worker", ok: true }]);
  assert.equal(messages.length, 2);

  const delivery = await getEffectiveDelivery(env, { userId: "worker", email: "worker@example.test" });
  assert.equal((await buildAndSendReport(env, "2026-09", {
    force: true, userId: "worker", to: delivery.recipients, timezone: delivery.schedule.timezone,
  })).ok, true);
  assert.equal(messages.length, 4);

  await sendScheduledReports(env, new Date("2026-10-01T06:00:00Z"));
  // Three team members share one report; solo and the other team get their own.
  assert.equal(messages.length, 8);
  const workerReports = messages.filter((message) => message.attachments?.some((a) =>
    Buffer.from(a.content).toString("utf8").includes("Total,8:00")));
  assert.deepEqual(workerReports.map((message) => message.to), [
    ["payroll@example.test"], ["AbrahamK@example.test"],
    ["payroll@example.test"], ["AbrahamK@example.test"],
    ["payroll@example.test"], ["AbrahamK@example.test"],
  ]);
  for (const message of workerReports) {
    assert.match(message.attachments[0].filename, /^clocked-2026-09(?:-\d+-worker)?\.csv$/);
  }
});

test("scheduled team delivery bundles members, retries failures and skips a successful repeat", async (t) => {
  const { env, request, sqlite } = fixture(t);
  await request(team, { recipients: ["payroll@example.test"], sendFrequency: "weekly", sendDay: 1, sendTime: "09:00", sendTimezone: "UTC", reportFormat: "workbook" });
  sqlite.exec(`INSERT INTO sessions (id, user_id, start_utc, end_utc) VALUES
    ('w', 'worker', '2026-09-29T09:00:00Z', '2026-09-29T10:00:00Z'),
    ('o', 'owner', '2026-09-29T09:00:00Z', '2026-09-29T11:00:00Z');`);
  const messages = [];
  let fail = true;
  t.mock.method(console, "error", () => {});
  Object.assign(env, { MAIL_FROM: "reports@example.test", EMAIL_PROVIDER: "cloudflare", EMAIL: { async send(message) {
    messages.push(message);
    if (fail) throw new Error("rejected");
    return { messageId: "ok" };
  } } });
  const due = new Date("2026-10-05T09:00:00Z");
  await sendScheduledReports(env, due);
  assert.equal(messages.length, 1);
  assert.equal(sqlite.prepare("SELECT COUNT(*) AS n FROM sent_reports").get().n, 0);
  fail = false;
  await sendScheduledReports(env, due);
  assert.equal(messages.length, 2);
  assert.equal(messages[1].attachments.length, 1);
  const book = read(messages[1].attachments[0].content, { type: "array" });
  assert.deepEqual([...book.SheetNames].sort(), ['Summary', 'admin', 'owner', 'worker']);
  assert.match(messages[1].subject, /Acme - 2026-09-28 to 2026-10-04/);
  assert.match(messages[1].text, /admin <admin@example.test>: 0:00 - No sessions recorded/);
  assert.equal(sqlite.prepare("SELECT COUNT(*) AS n FROM sent_reports").get().n, 3);
  await sendScheduledReports(env, due);
  assert.equal(messages.length, 2);
});

function scheduledMail(t, env, send) {
  const errors = [];
  t.mock.method(console, "error", (...args) => errors.push(args));
  Object.assign(env, { MAIL_FROM: "reports@example.test", EMAIL_PROVIDER: "cloudflare", EMAIL: { send } });
  return errors;
}

test("the scope migration protects old periods for personal and all current team deliveries", t => {
  const { sqlite } = testDatabase({ beforeMigration(name, db) {
    if (name !== "0038_sent_reports_scope.sql") return;
    db.exec(`INSERT INTO user (id,name,email,emailVerified,createdAt,updatedAt) VALUES ('u','User','u@example.test',1,1,1);
      INSERT INTO organization (id,name,slug,createdAt) VALUES ('a','Acme','acme',1),('b','Other','other',1);
      INSERT INTO member (id,organizationId,userId,role,createdAt) VALUES
        ('one','a','u','member',1),('two','b','u','member',2),('three','b','u','admin',3);
      INSERT INTO sent_reports VALUES ('2026-09','u','original'),('2026-08','former','earlier')`);
  } });
  t.after(() => sqlite.close());
  sqlite.exec("INSERT INTO sent_reports (period,userId,sent_utc) VALUES ('2026-10','u','legacy')");
  const rows = sqlite.prepare("SELECT * FROM sent_reports ORDER BY period, scope").all();
  assert.deepEqual(rows.map(r => [r.period, r.userId, r.scope, r.sent_utc]), [
    ["2026-08", "former", "", "earlier"],
    ["2026-09", "u", "", "original"], ["2026-09", "u", "a", "original"], ["2026-09", "u", "b", "original"],
    ["2026-10", "u", "", "legacy"],
  ]);
});

test("both teams receive their share of a member's hours once on the same schedule", async t => {
  const { env, sqlite } = fixture(t);
  sqlite.exec(`UPDATE member SET role='member' WHERE id='admin-a';
    INSERT INTO member (id,organizationId,userId,role,createdAt) VALUES ('worker-b','b','worker','member',2);
    INSERT INTO work_change (user_id,at_ms,org) VALUES ('worker',${Date.parse("2026-09-01T10:00:00Z")},'b');
    INSERT INTO sessions (id,user_id,start_utc,end_utc) VALUES ('shared','worker','2026-09-01T09:00:00Z','2026-09-01T12:00:00Z')`);
  const messages = [];
  scheduledMail(t, env, async message => { messages.push(message); });
  const due = new Date("2026-10-01T06:00:00Z");
  await sendScheduledReports(env, due);
  assert.equal(messages.length, 3);
  assert.match(messages.find(m => m.to.includes("owner@example.test")).text, /worker <worker@example.test>: 1:00/);
  assert.match(messages.find(m => m.to.includes("otherOwner@example.test")).text, /worker <worker@example.test>: 2:00/);
  assert.deepEqual(sqlite.prepare("SELECT scope FROM sent_reports WHERE userId='worker' ORDER BY scope").all().map(r => r.scope), ["a", "b"]);
  await sendScheduledReports(env, due);
  assert.equal(messages.length, 3);
});

test("cron reads only schedules on idle minutes and includes accounts with no settings when due", async t => {
  const { env } = fixture(t);
  const messages = [];
  scheduledMail(t, env, async message => { messages.push(message); });
  const queries = recordQueries(t, env.DB);
  await sendScheduledReports(env, new Date("2026-10-01T05:59:00Z"));
  assert.equal(queries.length, 1);
  assert.match(queries[0], /FROM org_settings\s+UNION SELECT .* FROM user_settings/);
  assert.doesNotMatch(queries[0], /first_membership/);
  assert.equal(messages.length, 0);
  await sendScheduledReports(env, new Date("2026-10-01T06:00:00Z"));
  assert.equal(queries.filter(sql => sql.includes("first_membership")).length, 1);
  assert.deepEqual(messages.flatMap(m => m.to).sort(),
    ["admin@example.test", "otherOwner@example.test", "owner@example.test", "solo@example.test"]);
  for (const time of ["06:05", "06:15", "07:00"]) {
    await sendScheduledReports(env, new Date(`2026-10-01T${time}:00Z`));
  }
  assert.equal(messages.length, 4);
});

for (const retry of [5, 15, 60]) {
  test(`scheduled reports retry at +${retry} minutes across midnight with the original period`, async (t) => {
    const { env, request, sqlite } = fixture(t);
    const settings = { ...chosen, sendFrequency: "weekly", sendDay: 1, sendTime: "23:58", sendTimezone: "UTC" };
    await request(personal, settings);
    await request(team, settings);
    const messages = [];
    const errors = scheduledMail(t, env, async message => {
      messages.push(message);
      if (messages.length <= 2) throw new Error("provider rejected reports@example.test");
    });
    const run = minutes => sendScheduledReports(env, new Date(Date.parse("2026-10-05T23:58:00Z") + minutes * 60_000));
    await run(0);
    assert.deepEqual(errors.filter(([label]) => label === "scheduled report failed").map(([, detail]) => detail), [
      { userId: "solo", period: "2026-09-28", error: "email send failed" },
      { organizationId: "a", period: "2026-09-28", error: "email send failed" },
    ]);
    await run(4);
    assert.equal(messages.length, 2);
    await run(retry);
    assert.equal(messages.length, 4);
    assert.deepEqual(messages.slice(2).map(m => m.subject), messages.slice(0, 2).map(m => m.subject));
    for (const minutes of [5, 15, 60]) if (minutes > retry) await run(minutes);
    assert.equal(messages.length, 4);
    sqlite.exec("DELETE FROM sent_reports");
    await run(61);
    assert.equal(messages.length, 4);
    assert.equal(errors.length, 4);
  });
}

test("a retry run that starts while the first run is still sending does not send a report twice", async t => {
  const { env, sqlite } = fixture(t);
  const messages = [];
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  scheduledMail(t, env, async message => {
    messages.push(message);
    if (messages.length === 1) await gate;
  });
  const first = sendScheduledReports(env, new Date("2026-10-01T06:00:00Z"));
  for (let i = 0; i < 500 && !messages.length; i++) await new Promise(resolve => setImmediate(resolve));
  assert.equal(messages.length, 1);
  await sendScheduledReports(env, new Date("2026-10-01T06:05:00Z"));
  release();
  await first;
  assert.deepEqual(messages.flatMap(m => m.to).sort(),
    ["admin@example.test", "otherOwner@example.test", "owner@example.test", "solo@example.test"]);
  assert.equal(sqlite.prepare("SELECT COUNT(*) AS n FROM settings WHERE key LIKE 'report-claim:%'").get().n, 0);
});

test("a claim left by a run that died does not block the report", async t => {
  const { env, sqlite } = fixture(t);
  const messages = [];
  scheduledMail(t, env, async message => { messages.push(message); });
  sqlite.prepare("INSERT INTO settings (key, value) VALUES ('report-claim:2026-09:user:solo', ?)").run(String(Date.now() - 5 * 60_000));
  await sendScheduledReports(env, new Date("2026-10-01T06:00:00Z"));
  assert.equal(messages.filter(m => m.to.includes("solo@example.test")).length, 1);
});

test("a recipient the provider refuses for good does not make the others get the report at every retry", async t => {
  const { env, sqlite } = fixture(t);
  sqlite.exec("INSERT INTO org_settings (organizationId, mail_to) VALUES ('a', 'payroll@example.test\nleft@example.test')");
  const messages = [];
  const errors = scheduledMail(t, env, async message => {
    if (message.to.includes("left@example.test")) throw Object.assign(new Error("suppressed"), { code: "E_RECIPIENT_SUPPRESSED" });
    messages.push(message);
  });
  for (const time of ["06:00", "06:05", "06:15", "07:00"]) await sendScheduledReports(env, new Date(`2026-10-01T${time}:00Z`));
  assert.equal(messages.filter(m => m.to.includes("payroll@example.test")).length, 1);
  assert.deepEqual(errors.filter(([label]) => label === "scheduled report failed").map(([, detail]) => detail),
    [{ organizationId: "a", period: "2026-09", error: "email send failed" }]);
  assert.equal(sqlite.prepare("SELECT COUNT(*) AS n FROM sent_reports WHERE scope='a'").get().n, 3);
});

test("a passing failure for one recipient is still retried for the whole list", async t => {
  const { env, sqlite } = fixture(t);
  sqlite.exec("INSERT INTO org_settings (organizationId, mail_to) VALUES ('a', 'payroll@example.test\nsecond@example.test')");
  const messages = [];
  let fail = true;
  scheduledMail(t, env, async message => {
    if (fail && message.to.includes("second@example.test")) throw Object.assign(new Error("busy"), { code: "E_INTERNAL_SERVER_ERROR" });
    messages.push(message);
  });
  await sendScheduledReports(env, new Date("2026-10-01T06:00:00Z"));
  fail = false;
  await sendScheduledReports(env, new Date("2026-10-01T06:05:00Z"));
  const received = address => messages.filter(m => m.to.includes(address)).length;
  assert.deepEqual([received("payroll@example.test"), received("second@example.test")], [2, 1]);
});

test("a failed report build does not prevent later accounts or teams from sending", async t => {
  const { env, sqlite } = fixture(t);
  sqlite.exec("INSERT INTO user (id,name,email,emailVerified,createdAt,updatedAt) VALUES ('second','second','second@example.test',1,1,1)");
  const messages = [];
  const errors = scheduledMail(t, env, async message => { messages.push(message); });
  const { prepare } = env.DB;
  const failed = new Set();
  t.mock.method(env.DB, "prepare", sql => {
    const statement = prepare(sql);
    if (!sql.includes("FROM sessions")) return statement;
    const bind = statement.bind;
    statement.bind = function (id, ...rest) {
      if (id === "solo" || id === "owner") {
        failed.add(id);
        throw new Error(id === "solo" ? "read failed" : "failed for owner@example.test");
      }
      return bind.call(this, id, ...rest);
    };
    return statement;
  });
  await sendScheduledReports(env, new Date("2026-10-01T06:00:00Z"));
  assert.deepEqual(failed, new Set(["solo", "owner"]));
  assert.deepEqual(messages.flatMap(m => m.to), ["second@example.test", "otherOwner@example.test"]);
  assert.deepEqual(errors, [
    ["scheduled report failed", { userId: "solo", period: "2026-09", error: "read failed" }],
    ["scheduled report failed", { organizationId: "a", period: "2026-09", error: "redacted" }],
  ]);
});

for (const target of [personal, team]) {
  test(`${target.kind} weekly delivery is opt-in, round-trips, validates weekdays, and can be disabled`, async (t) => {
    const { request, env } = fixture(t);
    const weekly = { ...chosen, sendFrequency: "weekly", sendDay: 5 };
    assert.equal((await request(target, weekly)).status, 200);
    const saved = await (await request(target)).json();
    assert.equal(saved.sendFrequency, "weekly");
    assert.equal(saved.sendDay, 5);
    if (target.kind === "team") {
      const effective = await getEffectiveDelivery(env, { userId: "worker", email: "worker@example.test" });
      assert.equal(effective.schedule.frequency, "weekly");
      assert.equal(effective.schedule.day, 5);
    }
    for (const patch of [{ sendDay: 8 }, { sendDay: 99 }, { sendFrequency: "daily" }]) {
      assert.equal((await request(target, { ...weekly, ...patch })).status, 400);
      assert.deepEqual(await (await request(target)).json(), saved);
    }
    await request(target, { ...weekly, sendDay: 0 });
    assert.equal((await (await request(target)).json()).sendDay, 0);
    await request(target, chosen);
    assert.equal((await (await request(target)).json()).sendFrequency, undefined);
  });
}

test("weekly cron emails and CSV contain only the completed week across New Year, and repeat sends skip", async (t) => {
  const { env, request, sqlite } = fixture(t);
  await request(personal, { recipients: ["solo@example.test"], sendFrequency: "weekly", sendDay: 1, sendTime: "09:00", sendTimezone: "Asia/Tokyo" });
  sqlite.exec(`INSERT INTO sessions (id, user_id, start_utc, end_utc, timezone) VALUES
    ('before', 'solo', '2025-12-28T13:00:00.000Z', '2025-12-28T14:00:00.000Z', 'Asia/Tokyo'),
    ('cross-start', 'solo', '2025-12-28T14:30:00.000Z', '2025-12-28T15:30:00.000Z', 'Asia/Tokyo'),
    ('new-year', 'solo', '2026-01-01T00:00:00.000Z', '2026-01-01T01:00:00.000Z', 'Asia/Tokyo'),
    ('cross-end', 'solo', '2026-01-04T14:30:00.000Z', '2026-01-04T15:30:00.000Z', 'Asia/Tokyo'),
    ('after', 'solo', '2026-01-05T00:00:00.000Z', '2026-01-05T01:00:00.000Z', 'Asia/Tokyo');
    INSERT INTO activity_day (user_id, day, app, project, secs, updated_at) VALUES
    ('solo', '2025-12-28', 'editor', 'Outside', 3600, 'now'),
    ('solo', '2025-12-29', 'editor', 'Weekly', 1800, 'now'),
    ('solo', '2026-01-01', 'editor', 'Weekly', 1800, 'now'),
    ('solo', '2026-01-05', 'editor', 'Outside', 3600, 'now');`);
  const messages = [];
  Object.assign(env, { MAIL_FROM: "reports@example.test", EMAIL_PROVIDER: "cloudflare", EMAIL: { async send(message) {
    messages.push(message);
    return { messageId: "id" };
  } } });
  sqlite.exec("INSERT INTO projects(id,owner_user_id,name,created_by,created_at) VALUES('weekly','solo','Weekly','solo',1)");
  sqlite.prepare("INSERT INTO project_override VALUES('weekly-label','solo',NULL,?,?,'weekly','solo',1)").run(Date.parse("2025-12-28T15:00:00Z"),Date.parse("2026-01-04T14:30:00Z"));
  const due = new Date("2026-01-05T00:00:00Z");
  await sendScheduledReports(env, due);
  assert.equal(messages.length, 1);
  assert.match(messages[0].subject, /2025-12-29 to 2026-01-04/);
  assert.match(messages[0].text, /Total hours: 2:00/);
  assert.match(messages[0].text, /Days worked: 3/);
  assert.match(messages[0].text, /Weekly: 1:30/);
  assert.match(messages[0].text, /No project: 0:30/);
  const csv = Buffer.from(messages[0].attachments[0].content).toString("utf8");
  assert.equal(messages[0].attachments[0].filename, "clocked-2025-12-29.csv");
  assert.match(csv, /December 29, 2025",00:00,00:30/);
  assert.match(csv, /January 4, 2026",23:30,00:00/);
  assert.doesNotMatch(csv, /December 28|January 5|Outside/);
  assert.match(csv, /Total,2:00/);
  await sendScheduledReports(env, due);
  assert.equal(messages.length, 1);
  await request(personal, { recipients: ["solo@example.test"], sendFrequency: "weekly", sendDay: 0 });
  await sendScheduledReports(env, new Date("2026-01-12T06:00:00Z"));
  assert.equal(messages.length, 1);
});

for (const target of [personal, team]) {
  test(target.kind + " saves fortnightly and twice-monthly schedules, including disabled schedules", async (t) => {
    const { request } = fixture(t);
    const fortnight = { ...chosen, sendDay: 5, sendFrequency: "biweekly", sendStartDate: "2028-03-03" };
    for (const sendStartDate of [undefined, "2028-02-31", "2028-03-04"]) {
      assert.equal((await request(target, { ...fortnight, sendStartDate })).status, 400);
    }
    for (const data of [fortnight, { ...fortnight, sendDay: 0 }, { ...chosen, sendDay: 1, sendFrequency: "semimonthly" }]) {
      assert.equal((await request(target, data)).status, 200);
      const saved = await (await request(target)).json();
      assert.equal(saved.sendFrequency, data.sendFrequency);
      assert.equal(saved.sendStartDate, data.sendStartDate);
      assert.equal(saved.sendDay, data.sendDay);
    }
  });
}

test("cron sends complete half-month and fortnight reports in local time only once", async (t) => {
  const { request, env, sqlite } = fixture(t);
  const messages = [];
  Object.assign(env, { MAIL_FROM: "reports@example.test", EMAIL_PROVIDER: "cloudflare", EMAIL: {
    async send(message) { messages.push(message); return { messageId: "id" }; },
  } });
  sqlite.exec(`INSERT INTO sessions (id,user_id,start_utc,end_utc,timezone) VALUES
    ('leap','solo','2028-02-29T00:00:00.000Z','2028-02-29T01:00:00.000Z','Asia/Tokyo'),
    ('march','solo','2028-03-01T00:00:00.000Z','2028-03-01T02:00:00.000Z','Asia/Tokyo')`);
  const settings = { ...chosen, sendDay: 1, sendTime: "08:00", sendTimezone: "Asia/Tokyo", sendFrequency: "semimonthly" };
  await request(personal, settings);
  const send = date => sendScheduledReports(env, new Date(date + "T23:00:00Z"));
  await send("2028-02-28");
  await send("2028-02-29");
  await send("2028-02-29");
  await send("2028-03-15");
  assert.equal(messages.length, 2);
  assert.match(messages[0].subject, /2028-02-16 to 2028-02-29/);
  assert.match(messages[0].text, /Total hours: 1:00/);
  assert.match(messages[1].subject, /2028-03-01 to 2028-03-15/);
  assert.match(messages[1].text, /Total hours: 2:00/);
  await request(personal, { ...settings, sendDay: 5, sendFrequency: "biweekly", sendStartDate: "2028-03-03" });
  await send("2028-02-17");
  await send("2028-03-02");
  await send("2028-03-09");
  await send("2028-03-16");
  assert.equal(messages.length, 4);
  assert.match(messages[2].subject, /2028-02-18 to 2028-03-02/);
  assert.match(messages[2].text, /Total hours: 3:00/);
  assert.match(messages[3].subject, /2028-03-03 to 2028-03-16/);
});
