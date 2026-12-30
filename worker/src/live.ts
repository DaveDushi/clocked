import { approvedSql } from "./approval.js";
import type { Env } from "./types";

// Tells an account's connected devices that something changed. A hint carries no
// data: devices refetch from the normal endpoints, so D1 stays the only truth.

export const DEVICE_HEADER = "x-clocked-device";
const BATCH = 20;

export type Part = "projects" | "sessions" | "policy";
export type Background = Pick<ExecutionContext, "waitUntil">;
/** Accounts by id, or every current member of a team. */
export type Audience = string[] | { team: string };
export interface AnnounceOptions {
  /** The phone that made the change redraws its own Lock Screen. */
  exceptDeviceId?: string | null;
  /** Lock Screen priority: true for switches and session changes, false for cosmetic ones. */
  urgent?: boolean;
  /** False when the change cannot appear on the Lock Screen. */
  push?: boolean;
  /** False when the device that made the change already has the result. */
  echo?: boolean;
  /** The account, when its widgets show this change, so its other phones' closed apps should refresh. */
  wake?: string;
}
export type Announce = (who: Audience, what: Part[], options?: AnnounceOptions) => void;

export const silent: Announce = () => {};

/** Announce for one request, which skips Lock Screen updates to the phone that sent it. */
export function announcer(env: Env, ctx?: Background, exceptDeviceId: string | null = null): Announce {
  return (who, what, options) => announce(env, ctx, who, what, { exceptDeviceId, ...options });
}

function background(ctx: Background | undefined, label: string, work: () => Promise<unknown>): void {
  const done = work().catch((e) => console.error(label, String((e as Error)?.message ?? e)));
  ctx?.waitUntil(done);
}

export const liveAccount = (live: NonNullable<Env["LIVE"]>, userId: string) => live.get(live.idFromName(userId));

/** Call after the change is committed. Never fails or delays the request. */
export function announce(
  env: Env, ctx: Background | undefined, who: Audience, what: Part[],
  { exceptDeviceId = null, urgent = false, push = true, echo = true, wake }: AnnounceOptions = {},
): void {
  const live = env.LIVE;
  if (!live) return;
  background(ctx, "announce failed:", async () => {
    const [filter, value] = Array.isArray(who)
      ? ["SELECT value FROM json_each(?1)", JSON.stringify(who)]
      : ["SELECT userId FROM member WHERE organizationId = ?1", who.team];
    const users = (await env.DB.prepare(`SELECT DISTINCT t.userId AS id,
        EXISTS (SELECT 1 FROM live_activity a WHERE a.user_id = t.userId) AS activity,
        EXISTS (SELECT 1 FROM device_push p WHERE p.user_id = t.userId AND p.device_id IS NOT ?2) AS phone
      FROM api_token t WHERE t.userId IN (${filter}) AND ${approvedSql("t.userId")}`)
      .bind(value, exceptDeviceId).all<{ id: string; activity: number; phone: number }>()).results;
    // Outside the batches, so a slow answer from Apple holds back nobody's hint.
    const failed = (e: unknown) => console.error("announce failed:", String((e as Error)?.message ?? e));
    const waking = (async () => {
      if (wake && users.some(({ id, phone }) => id === wake && phone)) await liveAccount(live, wake).wake(wake, exceptDeviceId);
    })().catch(failed);
    const visible = push && (what.includes("projects") || what.includes("sessions"));
    for (let i = 0; i < users.length; i += BATCH) {
      const sent = await Promise.allSettled(users.slice(i, i + BATCH).flatMap(({ id, activity }) => [
        Promise.resolve(liveAccount(live, id).notify(what, echo ? null : exceptDeviceId)),
        ...(visible && activity ? [Promise.resolve(liveAccount(live, id).push(id, exceptDeviceId, urgent))] : []),
      ]));
      for (const result of sent) if (result.status === "rejected") failed(result.reason);
    }
    await waking;
  });
}

/** Refresh the account's Lock Screens without telling its other devices to refetch. */
export function pushActivities(env: Env, ctx: Background | undefined, userId: string): void {
  const live = env.LIVE;
  if (live) background(ctx, "activity push failed:", async () => liveAccount(live, userId).push(userId, null, false));
}

/** Drop a revoked device's sockets, or all of the account's. */
export function closeLive(env: Env, ctx: Background | undefined, userId: string, deviceId: string | null): void {
  const live = env.LIVE;
  if (live) background(ctx, "live close failed:", async () => liveAccount(live, userId).close(deviceId));
}
