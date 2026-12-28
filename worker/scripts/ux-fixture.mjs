// Local Worker and D1 with a small team whose hours run up to today, for browser review.
// Usage: node scripts/ux-fixture.mjs   (CLOCKED_TEST_PORT overrides the port)
// Email uses the local send_email binding, which only writes messages to temp files.
import { spawn, spawnSync } from "node:child_process";
import { pbkdf2Sync, randomBytes } from "node:crypto";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const directory = mkdtempSync(join(tmpdir(), "clocked-ux-"));
const config = join(directory, "wrangler.json");
const state = join(directory, "state");
const port = Number(process.env.CLOCKED_TEST_PORT || 8795);
const base = `http://localhost:${port}`;
const cli = resolve(root, "node_modules/wrangler/bin/wrangler.js");
const password = "local-verification-password";
const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
writeFileSync(config, JSON.stringify({
  name: "clocked-ux-fixture", main: resolve(root, "src/index.ts"),
  assets: { directory: resolve(root, "public") },
  compatibility_date: "2026-07-01", compatibility_flags: ["nodejs_compat"],
  vars: { BETTER_AUTH_URL: base, BETTER_AUTH_SECRET: randomBytes(32).toString("hex"), REPORT_TZ: zone, MAIL_FROM: "local@example.test", MAIL_TO: "", EMAIL_PROVIDER: "cloudflare" },
  send_email: [{ name: "EMAIL" }],
  d1_databases: [{ binding: "DB", database_name: "clocked", database_id: "00000000-0000-0000-0000-000000000004", migrations_dir: resolve(root, "migrations") }],
}));
const env = { ...process.env, WRANGLER_SEND_METRICS: "false" };
function wrangler(args) {
  const result = spawnSync(process.execPath, [cli, ...args, "--config", config, "--persist-to", state], { cwd: directory, encoding: "utf8", env, timeout: 120_000 });
  if (result.status !== 0) throw new Error(result.stdout + result.stderr);
}

const sql = [];
const salt = randomBytes(16);
const hash = `pbkdf2$100000$${salt.toString("base64")}$${pbkdf2Sync(password, salt, 100000, 32, "sha256").toString("base64")}`;
function user(id, name) {
  sql.push(`INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES ('${id}', '${name}', '${id}@example.test', 1, '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z');`);
  sql.push(`INSERT INTO account (id, accountId, providerId, userId, password, createdAt, updatedAt) VALUES ('${id}', '${id}', 'credential', '${id}', '${hash}', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z');`);
  sql.push(`INSERT INTO user_approval (userId, approvedAt) VALUES ('${id}', datetime('now'));`);
}
function team(id, name) {
  sql.push(`INSERT INTO organization (id, name, slug, createdAt, metadata) VALUES ('${id}', '${name}', '${id}', '2025-01-01T00:00:00Z', '{"plan":"team"}');`);
  sql.push(`INSERT INTO org_settings (organizationId, mail_to, send_day, send_time, send_timezone) VALUES ('${id}', 'payroll@example.test', 1, '09:00', '${zone}');`);
}
let joined = 0;
function member(org, id, role) {
  sql.push(`INSERT INTO member (id, organizationId, userId, role, createdAt) VALUES ('${org}-${id}', '${org}', '${id}', '${role}', '2025-01-02T00:00:${String(joined++ % 60).padStart(2, "0")}Z');`);
}
function device(id) {
  sql.push(`INSERT INTO api_token (token, userId, createdAt, id, name) VALUES ('token-${id}', '${id}', '2025-01-02', 'device-${id}', 'Work laptop');`);
  sql.push(`INSERT INTO settings (key, value) VALUES ('device:device-${id}:connected', '1');`);
}
let count = 0;
function session(id, date, start, end, endReason = "lock", startReason = "unlock") {
  const at = (minutes) => new Date(date.getFullYear(), date.getMonth(), date.getDate(), 0, minutes);
  if (at(end) > new Date()) return;
  sql.push(`INSERT INTO sessions (id, user_id, start_utc, end_utc, start_reason, end_reason, timezone) VALUES ('session-${String(++count).padStart(6, "0")}', '${id}', '${at(start).toISOString()}', '${at(end).toISOString()}', '${startReason}', '${endReason}', '${zone}');`);
}
// Deterministic variation, so screenshots are comparable between runs.
let seed = 7;
const vary = (range) => { seed = (seed * 48271) % 2147483647; return seed % range; };
const now = new Date();
function hours(id, { months = 5, pace = 0, skip = 0, until = 0 } = {}) {
  const day = new Date(now.getFullYear(), now.getMonth() - months, 1);
  const last = new Date(now.getFullYear(), now.getMonth(), now.getDate() - until);
  for (; day <= last; day.setDate(day.getDate() + 1)) {
    if (day.getDay() === 0 || day.getDay() === 6 || (skip && vary(skip) === 0)) continue;
    const start = 505 + vary(50), lunch = 725 + vary(40), back = lunch + 25 + vary(40), end = 1000 + vary(80) + pace;
    if (vary(3) === 0) { session(id, day, start, start + 95, "idle"); session(id, day, start + 112, lunch, "lock", "active"); }
    else session(id, day, start, lunch);
    session(id, day, back, end, vary(4) === 0 ? "shutdown" : "suspend");
  }
}

for (const [id, name] of [["manager", "Morgan Hale"], ["ana", "Ana Ruiz"], ["ben", "Ben Okafor"], ["cy", "Cy Lindqvist"], ["dee", "Dee Park"], ["eli", "Eli Brooks"], ["faye", "Faye Chen"], ["gabe", "Gabe Patel"], ["solo", "Sam Solo"], ["newbie", "Nia New"], ["starter", "Stef Start"]]) user(id, name);
team("northwind", "Northwind Studio");
team("fresh", "Fresh Team");
member("northwind", "manager", "owner");
member("fresh", "starter", "owner");
for (const id of ["ana", "ben", "cy", "eli", "faye", "gabe", "newbie"]) member("northwind", id, "member");
member("northwind", "dee", "admin");
for (const id of ["manager", "ana", "ben", "cy", "dee", "eli", "solo"]) device(id);
hours("manager", { skip: 6 });
hours("ana");
hours("ben", { skip: 4, pace: 40 });
hours("cy", { pace: -90 });
hours("dee", { pace: 70 });
hours("eli", { until: 12 });
hours("gabe", { until: 45 });
hours("solo", { skip: 7 });
// Computers left on over the last weekend: a 15h 30m session within one day, and one that crosses midnight.
const saturday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - ((now.getDay() + 1) % 7 || 7));
session("ben", saturday, 480, 1410, "suspend");
session("solo", saturday, 1080, 2040, "suspend");

// A Tzav 8 period covering the last ten days, so it overlaps recorded and empty days.
const iso = (offset) => { const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() - offset); return [d.getFullYear(), d.getMonth() + 1, d.getDate()].map((part) => String(part).padStart(2, "0")).join("-"); };
for (const id of ["manager", "eli"]) sql.push(`INSERT INTO tzav8 (user_id, start, end, weekdays, membership_id) VALUES ('${id}', '${iso(10)}', '${iso(0)}', '1,2,3,4,5', 'northwind-${id}');`);
sql.push("INSERT INTO settings (key, value) VALUES ('org:northwind:tzav8', '1');");

console.log("Applying migrations");
wrangler(["d1", "migrations", "apply", "clocked", "--local"]);
const file = join(directory, "seed.sql");
writeFileSync(file, sql.join("\n"));
wrangler(["d1", "execute", "clocked", "--local", "--file", file]);

const server = spawn(process.execPath, [cli, "dev", "--local", "--port", String(port), "--config", config, "--persist-to", state], { cwd: directory, env, stdio: "inherit", windowsHide: true });
process.on("exit", () => server.kill());
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(0));
server.on("exit", (code) => process.exit(code ?? 0));
console.log(`Starting ${base}\nManagers: manager, dee. Workers: ana, ben, newbie (no data). No team: solo. Empty team: starter.\nEmail <name>@example.test, password ${password}`);
