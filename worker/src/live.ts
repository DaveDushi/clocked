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
  { exceptDeviceId = null, urgent = false, push = true }: AnnounceOptions = {},
): void {
  const live = env.LIVE;
  if (!live) return;
  background(ctx, "announce failed:", async () => {
    const [filter, value] = Array.isArray(who)
      ? ["SELECT value FROM json_each(?)", JSON.stringify(who)]
      : ["SELECT userId FROM member WHERE organizationId = ?", who.team];
    const users = (await env.DB.prepare(`SELECT DISTINCT t.userId AS id,
        EXISTS (SELECT 1 FROM live_activity a WHERE a.user_id = t.userId) AS activity
      FROM api_token t WHERE t.userId IN (${filter}) AND ${approvedSql("t.userId")}`).bind(value).all<{ id: string; activity: number }>()).results;
    const visible = push && (what.includes("projects") || what.includes("sessions"));
    for (let i = 0; i < users.length; i += BATCH) {
      const sent = await Promise.allSettled(users.slice(i, i + BATCH).flatMap(({ id, activity }) => [
        Promise.resolve(liveAccount(live, id).notify(what)),
        ...(visible && activity ? [Promise.resolve(liveAccount(live, id).push(id, exceptDeviceId, urgent))] : []),
      ]));
      for (const result of sent) {
        if (result.status === "rejected") console.error("announce failed:", String(result.reason?.message ?? result.reason));
      }
    }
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
