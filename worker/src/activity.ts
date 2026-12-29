import type { Env } from "./types";

// Acknowledge every queued row so older clients can retire their outbox.
export async function handleActivityIngest(req: Request, _env: Env, _userId: string) {
  const body = await req.json<{ days?: unknown }>().catch(() => null);
  return Response.json({ ok: true, accepted: Array.isArray(body?.days) ? body.days.length : 0, upserted: 0 });
}
