import { apnsSignin, postApns, type ApnsHost } from "./activity-push.js";
import { approvedSql } from "./approval.js";
import type { Env } from "./types";

// Wakes a closed iPhone app after a change made on another device, so its widgets
// catch up. The push carries no data: the app fetches, and D1 stays the only truth.

const APP_TOPIC = "com.easytomanage.clocked";
/** Apple advises at most two or three background pushes an hour. */
export const QUIET_MS = 20 * 60_000;
const QUIET = "quiet:";

interface Phone { device_id: string; token: string; environment: ApnsHost }
/** A phone pushed recently. `owed` means it gets one more push at `until`. */
interface Quiet { user: string; until: number; owed: boolean }

/**
 * One account's background pushes. A phone gets one at once, then at most one for everything in
 * the next twenty minutes. Kept in the object's storage, since its memory is gone within seconds.
 */
export class PhoneWaker {
  constructor(
    private readonly env: Env,
    private readonly storage: Pick<DurableObjectStorage, "kv" | "setAlarm">,
    private readonly now: () => number = Date.now,
  ) {}

  /** Call after a change. `except` is the device that made it. */
  async wake(userId: string, except: string | null): Promise<void> {
    const { env } = this;
    if (!env.APNS_KEY || !env.APNS_KEY_ID || !env.APNS_TEAM_ID) return;
    const phones = await this.phones(userId, except);
    // Nothing is awaited from here until every phone is held, so changes that arrive together share a push.
    const due = phones.filter(({ device_id }) => {
      const quiet = this.storage.kv.get<Quiet>(QUIET + device_id);
      if (!quiet || quiet.until <= this.now()) return true;
      this.owe(device_id);
      return false;
    });
    if (!due.length) return;
    for (const { device_id } of due) this.hold(userId, device_id);
    await this.arm();
    const missed = await this.send(due).catch((e) => {
      console.error("background push failed:", String((e as Error)?.message ?? e));
      return due;
    });
    for (const { device_id } of missed) this.owe(device_id);
  }

  /**
   * Runs when a quiet time ends. A failure here is dropped, or a key Apple rejects would be tried
   * forever. It never throws, because the runtime would run it again.
   */
  async due(): Promise<void> {
    try {
      const owed = new Set<string>();
      let userId = "";
      for (const [key, quiet] of [...this.storage.kv.list<Quiet>({ prefix: QUIET })]) {
        if (quiet.until > this.now()) continue;
        if (!quiet.owed) { this.storage.kv.delete(key); continue; }
        const deviceId = key.slice(QUIET.length);
        userId = quiet.user;
        owed.add(deviceId);
        this.hold(userId, deviceId);
      }
      await this.arm();
      if (owed.size) await this.send((await this.phones(userId, null)).filter((phone) => owed.has(phone.device_id)));
    } catch (e) {
      console.error("background push failed:", String((e as Error)?.message ?? e));
    }
  }

  private hold(user: string, deviceId: string): void {
    this.storage.kv.put<Quiet>(QUIET + deviceId, { user, until: this.now() + QUIET_MS, owed: false });
  }

  private owe(deviceId: string): void {
    const quiet = this.storage.kv.get<Quiet>(QUIET + deviceId);
    if (quiet && !quiet.owed) this.storage.kv.put<Quiet>(QUIET + deviceId, { ...quiet, owed: true });
  }

  /** The object has one alarm, set for the first quiet time to end. */
  private async arm(): Promise<void> {
    const ends = [...this.storage.kv.list<Quiet>({ prefix: QUIET })].map(([, quiet]) => quiet.until);
    if (ends.length) await this.storage.setAlarm(Math.min(...ends));
  }

  private async phones(userId: string, except: string | null): Promise<Phone[]> {
    return (await this.env.DB.prepare(`SELECT p.device_id, p.token, p.environment
      FROM device_push p JOIN api_token t ON t.id = p.device_id AND t.userId = p.user_id
      WHERE p.user_id = ? AND p.device_id IS NOT ? AND ${approvedSql("p.user_id")}`).bind(userId, except).all<Phone>()).results;
  }

  /** Returns the phones a later push may still reach. */
  private async send(phones: Phone[]): Promise<Phone[]> {
    if (!phones.length) return [];
    const seconds = Math.floor(this.now() / 1000);
    const signin = await apnsSignin(this.env, seconds);
    if (!signin) return [];
    const results = await Promise.allSettled(phones.map(async (phone) => {
      const { ok, dead } = await postApns(this.env, phone, signin, {
        "apns-push-type": "background", "apns-topic": APP_TOPIC, "apns-priority": "5", "apns-expiration": String(seconds + 3600),
      }, { aps: { "content-available": 1 } });
      // The phone may have uploaded a newer token meanwhile. Only forget the one just used.
      if (dead) {
        await this.env.DB.prepare("DELETE FROM device_push WHERE device_id = ? AND token = ?").bind(phone.device_id, phone.token).run();
      }
      return ok || dead;
    }));
    return phones.filter((_, i) => {
      const result = results[i];
      if (result.status === "fulfilled") return !result.value;
      console.error("apns request failed:", String(result.reason?.name ?? "error"));
      return true;
    });
  }
}

/** POST and DELETE /mobile/push for an authenticated, approved phone. */
export async function handleMobilePush(
  req: Request, env: Env, { userId, deviceId }: { userId: string; deviceId: string },
): Promise<Response> {
  const reply = (body: unknown, status = 200, headers: HeadersInit = {}) =>
    Response.json(body, { status, headers: { "cache-control": "no-store", ...headers } });
  if (req.method === "DELETE") {
    await env.DB.prepare("DELETE FROM device_push WHERE device_id = ?").bind(deviceId).run();
    return reply({ ok: true });
  }
  if (req.method !== "POST") return reply({ error: "method not allowed" }, 405, { Allow: "POST, DELETE" });
  const body = await req.json<Record<string, unknown> | null>().catch(() => null);
  const token = body?.token, environment = body?.environment;
  if (typeof token !== "string" || !/^[0-9a-f]{32,512}$/i.test(token)) return reply({ error: "Invalid push token." }, 400);
  if (environment !== "production" && environment !== "sandbox") {
    return reply({ error: "environment must be production or sandbox." }, 400);
  }
  // Stores nothing when the phone was signed out meanwhile.
  await env.DB.prepare(`INSERT INTO device_push (device_id, user_id, token, environment, updated_at)
      SELECT id, userId, ?1, ?2, ?3 FROM api_token WHERE id = ?4 AND userId = ?5
    ON CONFLICT(device_id) DO UPDATE SET user_id = excluded.user_id, token = excluded.token,
      environment = excluded.environment, updated_at = excluded.updated_at`)
    .bind(token, environment, Date.now(), deviceId, userId).run();
  return reply({ ok: true });
}
