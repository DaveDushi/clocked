import { isValidTimeZone } from "./schedule.js";
import { sanitizeSessionReason } from "./security.js";
import type { Env, SessionIn } from "./types";

/** Max sessions accepted in a single POST /sessions (DoS / cost guard). */
export const MAX_SESSIONS_PER_REQUEST = 500;
/** Reject sessions that claim to start more than this far in the future. */
const MAX_FUTURE_MS = 24 * 60 * 60 * 1000;
/** Only a session that ended this recently is worth telling the account's other devices about. */
const RECENT_MS = 24 * 60 * 60 * 1000;
/** Reject sessions older than this (bad client clocks / junk). */
const MAX_AGE_MS = 3 * 365 * 24 * 60 * 60 * 1000;

/**
 * POST /sessions — validate and upsert synced sessions (idempotent by id).
 * `userId` is the account resolved from the Bearer token; sessions are attributed
 * to it (null only for the legacy global-token path).
 *
 * Ownership: an existing row is only updated when `user_id` is null (legacy) or
 * already equals the caller — never reassigned across accounts.
 *
 * Returns `accepted` ids so the desktop client only marks those as synced.
 * `extra` adds fields to a 200 reply and runs once the sessions are stored.
 * `finished` runs once they are stored if one of an account's recent sessions has just ended.
 */
export async function handleIngest(
  req: Request,
  env: Env,
  userId: string | null,
  extra: () => Promise<Record<string, unknown>> = async () => ({}),
  finished: () => void = () => {},
): Promise<Response> {
  let body: unknown;
  try {
    body = await req.json();
  } catch {
    return json({ error: "invalid json" }, 400);
  }

  const raw = (body as { sessions?: unknown })?.sessions;
  if (!Array.isArray(raw)) {
    return json({ error: "sessions array required" }, 400);
  }
  if (raw.length > MAX_SESSIONS_PER_REQUEST) {
    return json(
      { error: `too many sessions (max ${MAX_SESSIONS_PER_REQUEST})` },
      413,
    );
  }

  const valid = raw.filter(isValid);
  if (valid.length === 0) {
    // Do not return a soft 200 that would let the client mark junk as synced.
    return json({ error: "no valid sessions", accepted: [] as string[], upserted: 0 }, 400);
  }

  // Who owns each id already and how it ended, and which ids were deleted by a manager or the user.
  const ownerById = new Map<string, string | null>();
  const endById = new Map<string, { end: number; reason: string | null }>();
  const deletedIds = new Set<string>();
  const known = await env.DB.prepare(
    `SELECT id, user_id, end_utc, end_reason, 0 AS gone FROM sessions WHERE id IN (SELECT value FROM json_each(?1))
     UNION ALL SELECT id, NULL, NULL, NULL, 1 FROM session_deletions WHERE id IN (SELECT value FROM json_each(?1))`,
  )
    .bind(JSON.stringify(valid.map((s) => s.id)))
    .all<{ id: string; user_id: string | null; end_utc: string | null; end_reason: string | null; gone: number }>();
  for (const row of known.results ?? []) {
    if (row.gone) deletedIds.add(row.id);
    else {
      ownerById.set(row.id, row.user_id);
      endById.set(row.id, { end: Date.parse(row.end_utc ?? ""), reason: row.end_reason });
    }
  }

  const accepted: string[] = [];
  const stmts: D1PreparedStatement[] = [];
  let ended = false;

  for (const s of valid) {
    if (deletedIds.has(s.id)) {
      // Count as accepted so the desktop marks it synced and stops retrying.
      accepted.push(s.id);
      continue;
    }
    if (ownerById.has(s.id)) {
      const owner = ownerById.get(s.id) ?? null;
      // Block cross-account takeover; allow update when unattributed or same owner.
      if (owner != null && userId != null && owner !== userId) continue;
      if (owner != null && userId == null) continue; // legacy global token cannot steal
    }

    // A running session uploads a "checkpoint" every minute. Retries and an old history sent again are not news either.
    const endReason = sanitizeSessionReason(s.end_reason), end = Date.parse(s.end_utc), before = endById.get(s.id);
    ended ||= endReason !== "checkpoint" && end > Date.now() - RECENT_MS && !(before?.end === end && before.reason === endReason);

    // Checked again here so a deletion that lands after the lookup is not undone.
    stmts.push(
      env.DB.prepare(
        `INSERT INTO sessions (id, start_utc, end_utc, start_reason, end_reason, timezone, user_id)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7
          WHERE NOT EXISTS (SELECT 1 FROM session_deletions WHERE id = ?1)
         ON CONFLICT(id) DO UPDATE SET
           start_utc    = excluded.start_utc,
           end_utc      = excluded.end_utc,
           start_reason = excluded.start_reason,
           end_reason   = excluded.end_reason,
           timezone     = COALESCE(excluded.timezone, sessions.timezone),
           user_id      = COALESCE(sessions.user_id, excluded.user_id)`,
      ).bind(
        s.id,
        s.start_utc,
        s.end_utc,
        sanitizeSessionReason(s.start_reason),
        endReason,
        isValidTimeZone(s.timezone) ? s.timezone : null,
        userId,
      ),
    );
    accepted.push(s.id);
  }

  if (stmts.length === 0) {
    // All rejected, or only tombstoned (still return accepted so client settles).
    if (accepted.length > 0) {
      return json({ ok: true, upserted: 0, accepted, ...await extra() });
    }
    return json({ error: "no sessions accepted", accepted: [], upserted: 0 }, 409);
  }

  await env.DB.batch(stmts);
  if (ended && userId != null) finished();

  return json({ ok: true, upserted: stmts.length, accepted, ...await extra() });
}

const MAX_REASON_LEN = 64;
const MAX_ID_LEN = 128;
/** Reject absurd multi-year spans (likely bad client data). */
const MAX_DURATION_MS = 1000 * 60 * 60 * 24 * 40; // 40 days
/** Desktop uses UUID v4; accept UUID-ish ids (with optional common prefixes). */
export const SESSION_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{7,127}$/;

function isValid(s: unknown): s is SessionIn {
  const o = s as Record<string, unknown>;
  if (
    !o ||
    typeof o.id !== "string" ||
    typeof o.start_utc !== "string" ||
    typeof o.end_utc !== "string"
  ) {
    return false;
  }
  if (o.id.length === 0 || o.id.length > MAX_ID_LEN || !SESSION_ID.test(o.id)) return false;
  const start = Date.parse(o.start_utc);
  const end = Date.parse(o.end_utc);
  if (Number.isNaN(start) || Number.isNaN(end) || end <= start) return false;
  if (end - start > MAX_DURATION_MS) return false;
  const now = Date.now();
  if (start > now + MAX_FUTURE_MS) return false;
  if (end < now - MAX_AGE_MS) return false;
  if (
    o.start_reason != null &&
    (typeof o.start_reason !== "string" || o.start_reason.length > MAX_REASON_LEN)
  ) {
    return false;
  }
  if (
    o.end_reason != null &&
    (typeof o.end_reason !== "string" || o.end_reason.length > MAX_REASON_LEN)
  ) {
    return false;
  }
  return true;
}

function json(obj: unknown, status = 200): Response {
  return new Response(JSON.stringify(obj), {
    status,
    headers: { "content-type": "application/json" },
  });
}
