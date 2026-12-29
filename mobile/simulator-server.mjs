// Run a disposable local Worker with an approved test account for iOS Simulator.
import { spawnSync } from "node:child_process";
import { createHash, randomBytes, pbkdf2Sync } from "node:crypto";
import { fileURLToPath } from "node:url";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const worker = fileURLToPath(new URL("../worker/", import.meta.url));
const state = mkdtempSync(join(tmpdir(), "clocked-simulator-"));
// Isolate the simulator from the production route, credentials and email bindings.
const config = join(state, "wrangler.json");
writeFileSync(config, JSON.stringify({
  name: "clocked-simulator", main: join(worker, "src/entry.ts"),
  compatibility_date: "2026-07-01", compatibility_flags: ["nodejs_compat"],
  assets: { directory: join(worker, "public") },
  d1_databases: [{ binding: "DB", database_name: "clocked", database_id: "local-simulator",
    migrations_dir: join(worker, "migrations") }],
  durable_objects: { bindings: [{ name: "LIVE", class_name: "LiveAccount" }] },
  migrations: [{ tag: "v1", new_sqlite_classes: ["LiveAccount"] }],
  vars: { BETTER_AUTH_URL: "http://127.0.0.1:8788", BETTER_AUTH_SECRET: randomBytes(32).toString("hex"),
    REPORT_TZ: "UTC" }
}));
function wrangler(...args) {
  const result = spawnSync(process.execPath, [
    "node_modules/wrangler/bin/wrangler.js", ...args, "--local", "--persist-to", state,
    "--config", config
  ], { cwd: worker, stdio: ["ignore", args[0] === "dev" ? "inherit" : "pipe", "inherit"],
       env: { ...process.env, CI: "1" } });
  if (result.error) throw result.error;
  if (result.status && result.stdout) console.error(result.stdout.toString());
  process.exitCode = result.status ?? 1;
  if (process.exitCode) process.exit(process.exitCode);
}

wrangler("d1", "migrations", "apply", "clocked");
const token = "clk_" + randomBytes(24).toString("base64url");
const hash = createHash("sha256").update(token).digest("hex");
const password = randomBytes(12).toString("base64url");
const salt = randomBytes(16);
const digest = pbkdf2Sync(password, salt, 100000, 32, "sha256").toString("base64");
wrangler("d1", "execute", "clocked", "--command", `
  INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt)
    VALUES('sim','Simulator','sim@example.invalid',1,datetime('now'),datetime('now'));
  INSERT INTO user_approval(userId,approvedAt) VALUES('sim',datetime('now'));
  INSERT INTO account(id,accountId,providerId,userId,password,createdAt,updatedAt)
    VALUES('sim','sim','credential','sim','pbkdf2$100000$${salt.toString("base64")}$${digest}',datetime('now'),datetime('now'));
  INSERT INTO api_token(token,token_hash,userId,id,name,createdAt)
    VALUES('h:${hash}','${hash}','sim','sim-device','iPhone',datetime('now'));
  INSERT INTO user_settings(userId,projects_enabled) VALUES('sim',1)
    ON CONFLICT(userId) DO UPDATE SET projects_enabled=1;
  INSERT INTO projects(id,owner_user_id,name,color,created_by,created_at) VALUES
    ('design','sim','Design','#f5a63c','sim',(unixepoch()-32400)*1000),
    ('research','sim','Research','#66b7d4','sim',(unixepoch()-32400)*1000);
  INSERT INTO project_change(id,user_id,at_ms,project_id,created_at) VALUES
    ('first','sim',(unixepoch()-28800)*1000,'design',unixepoch()*1000),
    ('second','sim',(unixepoch()-14400)*1000,'research',unixepoch()*1000);
  INSERT INTO mobile_session(id,user_id,start_ms)
    VALUES('f5211968-8082-4618-8112-0b9a20a734e3','sim',(unixepoch()-32400)*1000);
`);
console.log("Simulator-only device token", token);
console.log("Simulator login: sim@example.invalid", password);
wrangler("dev", "--ip", "127.0.0.1", "--port", "8788", "--no-show-interactive-dev-session");
