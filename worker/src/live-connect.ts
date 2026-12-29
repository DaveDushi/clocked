import { isApproved } from "./approval.js";
import { DEVICE_HEADER, liveAccount } from "./live.js";
import { rateLimitAllowDurable } from "./rate-limit.js";
import { tokenOwner } from "./tokens.js";
import type { Env } from "./types";

/** GET /desktop/live and /mobile/live. */
export async function handleLive(req: Request, env: Env): Promise<Response> {
  const fail = (error: string, status: number, headers: HeadersInit = {}) =>
    Response.json({ error }, { status, headers: { "cache-control": "no-store", ...headers } });
  if (!env.LIVE) return fail("not found", 404);
  if (req.headers.get("upgrade")?.toLowerCase() !== "websocket") {
    return fail("websocket required", 426, { Upgrade: "websocket" });
  }
  const bearer = /^Bearer\s+(\S+)$/i.exec(req.headers.get("authorization") ?? "")?.[1];
  const owner = bearer ? await tokenOwner(env, bearer) : null;
  if (!owner) return fail("unauthorized", 401);
  if (!(await rateLimitAllowDurable(env.DB, `live:${owner.userId}`, 60, 60_000))) return fail("too many requests", 429);
  if (!(await isApproved(env, owner.userId))) return fail("account pending approval", 403);
  // The device token stops here; the object only needs to know which device this is.
  return liveAccount(env.LIVE, owner.userId).fetch("https://live/", {
    headers: { Upgrade: "websocket", [DEVICE_HEADER]: owner.deviceId },
  });
}
