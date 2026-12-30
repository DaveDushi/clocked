import { approvedSql } from "./approval.js";
import { capMobileSessions, findShift, MOBILE_SESSION_CAP_MS, type MobileSession } from "./mobile-sessions.js";
import { activeProjects } from "./projects.js";
import type { Env } from "./types";

// Lock Screen updates. Each send reads the current state from D1, so a late or
// merged request can only ever deliver something newer.

const TOPIC = "com.easytomanage.clocked.push-type.liveactivity";
const HOSTS = { production: "https://api.push.apple.com", sandbox: "https://api.sandbox.push.apple.com" };
export type ApnsHost = keyof typeof HOSTS;
/** Swift's JSONDecoder counts dates in seconds from 2001-01-01. */
const SWIFT_EPOCH = 978307200;
const SIGNIN_KEY = "apns:signin";
const SIGNIN_SECONDS = 45 * 60;

/** Mirrors ClockAttributes.ContentState in mobile/Shared/SessionStore.swift. */
interface ContentState {
  current?: MobileSession;
  endedAt?: number;
  projectName?: string;
  projectColor?: string;
  alternateProjectId?: string;
  alternateProjectName?: string;
  /** The workspace the alternate project belongs to. "" is Personal. */
  scope?: string;
}

interface ActivityRow { device_id: string; shift_id: string; token: string; environment: ApnsHost }
interface Signin { fingerprint: string; iat: number; jwt: string }

const base64url = (bytes: Uint8Array) =>
  btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");

/**
 * One signed token for every account. Apple rejects a team that keeps changing
 * its token, so the first signer to store one wins and the rest use it.
 */
export async function apnsSignin(env: Env, nowSeconds: number): Promise<string | null> {
  const { APNS_KEY: pem, APNS_KEY_ID: kid, APNS_TEAM_ID: iss } = env;
  if (!pem || !kid || !iss) return null;
  const encode = (value: string) => new TextEncoder().encode(value);
  const digest = await crypto.subtle.digest("SHA-256", encode(JSON.stringify([pem, kid, iss])));
  const fingerprint = base64url(new Uint8Array(digest));
  const usable = async () => {
    const row = await env.DB.prepare("SELECT value FROM settings WHERE key = ?").bind(SIGNIN_KEY).first<{ value: string }>();
    const saved = row && JSON.parse(row.value) as Signin;
    return saved && saved.fingerprint === fingerprint && saved.iat > nowSeconds - SIGNIN_SECONDS ? saved.jwt : null;
  };
  const existing = await usable();
  if (existing) return existing;

  const der = Uint8Array.from(atob(pem.replace(/-----[^-]+-----|\\n|\s/g, "")), (c) => c.charCodeAt(0));
  const key = await crypto.subtle.importKey("pkcs8", der, { name: "ECDSA", namedCurve: "P-256" }, false, ["sign"]);
  const unsigned = [{ alg: "ES256", kid }, { iss, iat: nowSeconds }]
    .map((part) => base64url(encode(JSON.stringify(part)))).join(".");
  const signature = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, key, encode(unsigned));
  const signin: Signin = { fingerprint, iat: nowSeconds, jwt: `${unsigned}.${base64url(new Uint8Array(signature))}` };
  await env.DB.prepare(`INSERT INTO settings (key, value) VALUES (?1, ?2)
    ON CONFLICT(key) DO UPDATE SET value = excluded.value
    WHERE json_extract(settings.value, '$.iat') <= ?3 OR json_extract(settings.value, '$.fingerprint') <> ?4`)
    .bind(SIGNIN_KEY, JSON.stringify(signin), nowSeconds - SIGNIN_SECONDS, fingerprint).run();
  return await usable() ?? signin.jwt;
}

/** Sends one push. `dead` means Apple no longer knows the token. Rejects when Apple cannot be reached. */
export async function postApns(
  env: Env, { token, environment }: { token: string; environment: ApnsHost }, signin: string, headers: Record<string, string>, body: unknown,
): Promise<{ ok: boolean; dead: boolean }> {
  const response = await fetch(`${env.APNS_HOST || HOSTS[environment]}/3/device/${token}`, {
    method: "POST",
    headers: { authorization: "bearer " + signin, "content-type": "application/json", ...headers },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(10_000),
  });
  const reply = await response.json<{ reason?: unknown }>().catch(() => null);
  const reason = typeof reply?.reason === "string" ? reply.reason.slice(0, 64) : "";
  if (!response.ok) console.error("apns rejected a push:", response.status, reason);
  return { ok: response.ok, dead: !response.ok && (response.status === 410 || reason === "BadDeviceToken") };
}

async function contentState(env: Env, userId: string, shiftId: string, projects: ContentState, now: number): Promise<ContentState> {
  const session = await findShift(env, userId, shiftId);
  if (session && session.endMs === null) return { current: session, ...projects };
  return { current: session ?? undefined, endedAt: (session?.endMs ?? now) / 1000 - SWIFT_EPOCH };
}

async function shownProjects(env: Env, userId: string): Promise<ContentState> {
  const { scope, projects, activeProjectId } = await activeProjects(env, userId);
  const available = projects.filter((p) => p.archivedAt === null);
  const selected = available.find((p) => p.id === activeProjectId);
  const alternate = available.find((p) => p.id !== activeProjectId);
  return {
    projectName: selected?.name, projectColor: selected?.color,
    alternateProjectId: alternate?.id, alternateProjectName: alternate?.name, scope,
  };
}

/** Sends one account's updates one at a time. Requests made during a send share the next one. */
export class ActivityPusher {
  private lastTimestamp = 0;
  private running: Promise<void> | null = null;
  private sending: { except: string | null } | null = null;
  private next: { except: string | null; urgent: boolean } | null = null;

  constructor(
    private readonly env: Env,
    private readonly now: () => number = Date.now,
    private readonly wait: (ms: number) => Promise<void> = (ms) => new Promise((done) => setTimeout(done, ms)),
  ) {}

  push(userId: string, except: string | null, urgent: boolean): Promise<void> {
    // A send already under way may carry older state to `except`, so that phone
    // is only skipped again if the running send skips it too.
    const others = [this.sending, this.next].flatMap((send) => send ? [send.except] : []);
    this.next = {
      except: others.every((other) => other === except) ? except : null,
      urgent: urgent || !!this.next?.urgent,
    };
    return this.running ??= this.drain(userId);
  }

  private async drain(userId: string): Promise<void> {
    while (this.next) {
      // iOS drops an update that is not newer than the last one it applied, and
      // timestamps are whole seconds. Requests made while waiting join this send.
      const early = (this.lastTimestamp + 1) * 1000 - this.now();
      if (early > 0) {
        await this.wait(early);
        continue;
      }
      const { except, urgent } = this.next;
      this.next = null;
      this.sending = { except };
      try {
        await this.send(userId, except, urgent);
      } catch (e) {
        console.error("activity push failed:", String((e as Error)?.message ?? e));
      }
      this.sending = null;
    }
    this.running = null;
  }

  private async recipients(userId: string, except: string | null): Promise<ActivityRow[]> {
    return (await this.env.DB.prepare(`SELECT a.device_id, a.shift_id, a.token, a.environment
      FROM live_activity a JOIN api_token t ON t.id = a.device_id AND t.userId = a.user_id
      WHERE a.user_id = ? AND a.device_id IS NOT ? AND ${approvedSql("a.user_id")}`).bind(userId, except).all<ActivityRow>()).results;
  }

  private async send(userId: string, except: string | null, urgent: boolean): Promise<void> {
    const { env } = this;
    if (!env.APNS_KEY || !env.APNS_KEY_ID || !env.APNS_TEAM_ID) return;
    const rows = await this.recipients(userId, except);
    if (!rows.length) return;
    const now = this.now();
    await capMobileSessions(env, now, userId);
    const signin = await apnsSignin(env, Math.floor(now / 1000));
    if (!signin) return;
    const projects = await shownProjects(env, userId);
    const states = await Promise.all(rows.map((row) => contentState(env, userId, row.shift_id, projects, now)));
    // A device may have been revoked, or its token replaced, while the state was read.
    const still = new Set((await this.recipients(userId, except)).map((row) => JSON.stringify(row)));
    const sends = rows.map((row, i) => ({ row, state: states[i] })).filter(({ row }) => still.has(JSON.stringify(row)));
    if (!sends.length) return;
    const timestamp = this.lastTimestamp = Math.floor(now / 1000);
    const results = await Promise.allSettled(sends.map(({ row, state }) => this.deliver(row, state, timestamp, signin, urgent)));
    for (const result of results) {
      if (result.status === "rejected") console.error("apns request failed:", String(result.reason?.name ?? "error"));
    }
  }

  private async deliver(row: ActivityRow, state: ContentState, timestamp: number, signin: string, urgent: boolean): Promise<void> {
    const ended = state.endedAt !== undefined;
    const { current } = state;
    const aps = {
      timestamp,
      event: ended ? "end" : "update",
      ...(ended || !current ? { "dismissal-date": timestamp }
        : { "stale-date": Math.floor(((current.shiftStartMs ?? current.startMs) + MOBILE_SESSION_CAP_MS) / 1000) }),
      "content-state": state,
    };
    const { ok, dead } = await postApns(this.env, row, signin, {
      "apns-push-type": "liveactivity", "apns-topic": TOPIC, "apns-priority": urgent || ended ? "10" : "5",
    }, { aps });
    if (ok ? ended : dead) {
      // The phone may have uploaded a newer token meanwhile. Only forget the one just used.
      await this.env.DB.prepare("DELETE FROM live_activity WHERE device_id = ? AND shift_id = ? AND token = ?")
        .bind(row.device_id, row.shift_id, row.token).run();
    }
  }
}

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;

/** POST and DELETE /mobile/activity for an authenticated, approved phone. `saved` runs after a new token is stored. */
export async function handleMobileActivity(
  req: Request, env: Env, { userId, deviceId }: { userId: string; deviceId: string }, saved: () => void = () => {},
): Promise<Response> {
  const reply = (body: unknown, status = 200, headers: HeadersInit = {}) =>
    Response.json(body, { status, headers: { "cache-control": "no-store", ...headers } });
  if (req.method !== "POST" && req.method !== "DELETE") return reply({ error: "method not allowed" }, 405, { Allow: "POST, DELETE" });
  const body = await req.json<Record<string, unknown> | null>().catch(() => null);
  const shiftId = body?.shiftId;
  if (typeof shiftId !== "string" || !UUID.test(shiftId)) return reply({ error: "shiftId must be a UUID." }, 400);
  if (req.method === "DELETE") {
    await env.DB.prepare("DELETE FROM live_activity WHERE device_id = ? AND shift_id = ? COLLATE NOCASE").bind(deviceId, shiftId).run();
    return reply({ ok: true });
  }
  const { token, environment } = body!;
  if (typeof token !== "string" || !/^[0-9a-f]{32,512}$/i.test(token)) return reply({ error: "Invalid push token." }, 400);
  if (environment !== "production" && environment !== "sandbox") {
    return reply({ error: "environment must be production or sandbox." }, 400);
  }
  if (!(await findShift(env, userId, shiftId))) return reply({ error: "Session not found." }, 404);
  // Skipped when nothing changed, or when the phone was signed out meanwhile.
  const result = await env.DB.prepare(`INSERT INTO live_activity (device_id, shift_id, user_id, token, environment, updated_at)
      SELECT id, ?1, userId, ?2, ?3, ?4 FROM api_token WHERE id = ?5 AND userId = ?6
    ON CONFLICT(device_id, shift_id) DO UPDATE SET user_id = excluded.user_id, token = excluded.token,
      environment = excluded.environment, updated_at = excluded.updated_at
    WHERE token <> excluded.token OR environment <> excluded.environment`)
    .bind(shiftId.toLowerCase(), token, environment, Date.now(), deviceId, userId).run();
  if (result.meta.changes) saved();
  return reply({ ok: true });
}
