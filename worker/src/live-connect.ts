import { requireDevice } from "./device-auth.js";
import { DEVICE_HEADER, liveAccount } from "./live.js";
import type { Env } from "./types";

/** GET /desktop/live and /mobile/live. */
export async function handleLive(req: Request, env: Env): Promise<Response> {
  const fail = (error: string, status: number, headers: HeadersInit = {}) =>
    Response.json({ error }, { status, headers: { "cache-control": "no-store", ...headers } });
  if (!env.LIVE) return fail("not found", 404);
  if (req.headers.get("upgrade")?.toLowerCase() !== "websocket") {
    return fail("websocket required", 426, { Upgrade: "websocket" });
  }
  const owner = await requireDevice(req, env, { userLimit: { key: "live:", max: 60 } });
  if (owner instanceof Response) return owner;
  // The device token stops here; the object only needs to know which device this is.
  return liveAccount(env.LIVE, owner.userId).fetch("https://live/", {
    headers: { Upgrade: "websocket", [DEVICE_HEADER]: owner.deviceId },
  });
}
