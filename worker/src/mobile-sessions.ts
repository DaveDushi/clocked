import { workedSinceQuery, workedSpans } from "./hours.js";
import { silent, type Announce } from "./live.js";
import { isManagerRole } from "./memberships.js";
import { isValidTimeZone } from "./schedule.js";
import { changesFor, scopedRows, workScope } from "./team-scope.js";
import { getWorkerEditPermission } from "./worker-permissions.js";
import type { Env } from "./types";

export const MOBILE_SESSION_CAP_MS = 8 * 60 * 60 * 1000;
const RECENT_MS = 7 * 24 * 60 * 60 * 1000;
const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;

export interface MobileSession {
  id: string;
  startMs: number;
  endMs: number | null;
  needsReview: boolean;
  pausedMs?: number;
  shiftId?: string;
  shiftStartMs?: number;
  workedMs?: number;
}

/** The recorded phone session joined to the row that currently counts in reports. */
interface MobileRow {
  id: string;
  start_ms: number;
  end_ms: number | null;
  capped: number;
  paused_ms: number | null;
  shift_id: string | null;
  shift_start_ms: number | null;
  worked_ms: number;
  report_id: string | null;
  start_utc: string | null;
  end_utc: string | null;
  timezone: string | null;
}

// Zero-length rows only mark ids that were stopped before their start arrived.
// The unary plus keeps SQLite on the two id indexes instead of scanning every session the user has.
const MOBILE_ROWS = `SELECT m.id, m.start_ms, m.end_ms, m.capped, m.paused_ms, m.shift_id, m.shift_start_ms, m.worked_ms,
    s.id AS report_id, s.start_utc, s.end_utc, s.timezone
  FROM mobile_session m
  LEFT JOIN sessions s ON (s.id = m.id OR s.replaces_id = m.id)
    AND +s.user_id = m.user_id AND m.end_ms > m.start_ms
  WHERE m.user_id = ?`;

function fail(error: string, status: number): Response {
  return Response.json({ error }, { status, headers: { "cache-control": "no-store" } });
}

function toSession(row: MobileRow): MobileSession {
  return {
    id: row.id,
    startMs: row.start_utc ? Date.parse(row.start_utc) : row.start_ms,
    endMs: row.end_utc ? Date.parse(row.end_utc) : row.end_ms,
    pausedMs: row.end_ms === null ? row.paused_ms ?? undefined : undefined,
    shiftId: row.shift_id ?? undefined,
    shiftStartMs: row.shift_start_ms ?? undefined,
    workedMs: row.worked_ms || undefined,
    // Any replacement, from the phone or the dashboard, counts as reviewed.
    needsReview: row.capped === 1 && row.report_id === row.id,
  };
}

function capStatement(env: Env, now: number, userId?: string): D1PreparedStatement {
  const sql = `UPDATE mobile_session SET
      end_ms = COALESCE(paused_ms, COALESCE(shift_start_ms, start_ms) + ${MOBILE_SESSION_CAP_MS}),
      capped = paused_ms IS NULL
    WHERE end_ms IS NULL AND COALESCE(shift_start_ms, start_ms) <= ?`;
  const limit = now - MOBILE_SESSION_CAP_MS;
  return userId === undefined
    ? env.DB.prepare(sql).bind(limit)
    : env.DB.prepare(sql + " AND user_id = ?").bind(limit, userId);
}

/** Close phone sessions that reached the limit, for one account or for everyone. */
export async function capMobileSessions(env: Env, now = Date.now(), userId?: string): Promise<void> {
  await capStatement(env, now, userId).run();
}

type Rows<T> = { results: T[]; meta: { changes: number } };

/** The reads every reply is built from. `since` is the phone's local midnight, sent so the reply can carry the whole day on every device. */
function replyReads(env: Env, userId: string, now: number, since: string | null) {
  // A phone whose clock runs ahead still gets its sessions, without the day.
  const day = since ? workedSinceQuery(env, userId, Number(since), now) : null;
  // The first condition is implied by the second. It needs only `m`, so old rows are dropped before the join.
  const list = env.DB.prepare(`${MOBILE_ROWS}
      AND (m.end_ms IS NULL OR m.end_ms >= ?2 OR m.capped = 1)
      AND (m.end_ms IS NULL OR (s.id IS NOT NULL AND (m.end_ms >= ?2 OR (m.capped = 1 AND s.id = m.id))))
    ORDER BY m.start_ms DESC`).bind(userId, now - RECENT_MS);
  return {
    statements: day ? [day, list] : [list],
    respond(results: unknown[]): Response {
      const rows = (results.at(-1) as Rows<MobileRow>).results;
      const today = day ? workedSpans((results[0] as Rows<{ start_utc: string; end_utc: string }>).results, Number(since)) : null;
      return Response.json({ sessions: rows.map(toSession), ...(today && { today }) }, { headers: { "cache-control": "no-store" } });
    },
  };
}

function findSession(env: Env, userId: string, id: string): Promise<MobileRow | null> {
  return env.DB.prepare(`${MOBILE_ROWS} AND m.id = ?`).bind(userId, id).first<MobileRow>();
}

/** The part of a shift that is still open, or its last one. A resumed shift spans several rows. */
export async function findShift(env: Env, userId: string, shiftId: string): Promise<MobileSession | null> {
  const row = await env.DB.prepare(`${MOBILE_ROWS} AND COALESCE(m.shift_id, m.id) = ? COLLATE NOCASE
    ORDER BY m.end_ms IS NULL DESC, m.start_ms DESC LIMIT 1`).bind(userId, shiftId).first<MobileRow>();
  return row && toSession(row);
}

/** Every team that owns part of the interval must let this account edit its times. */
async function canEditInterval(env: Env, userId: string, start: string, end: string): Promise<boolean> {
  const changes = await changesFor(env, userId);
  for (const org of new Set(changes.map((change) => change.org))) {
    if (!org || !scopedRows([{ start_utc: start, end_utc: end }], workScope(changes, org)).length) continue;
    const member = await env.DB.prepare("SELECT role FROM work_member WHERE userId = ? AND organizationId = ?")
      .bind(userId, org).first<{ role: string }>();
    if (!member) return false;
    if (!isManagerRole(member.role) && await getWorkerEditPermission(env, org) !== "full") return false;
  }
  return true;
}

/** Returns whether it wrote anything, or the error to send back. */
async function edit(env: Env, userId: string, id: string, endMs: unknown, now: number): Promise<Response | boolean> {
  if (typeof endMs !== "number" || !Number.isSafeInteger(endMs)) return fail("endMs must be a whole number of milliseconds.", 400);
  const row = await findSession(env, userId, id);
  if (row && row.end_ms === null) return fail("Stop the session before editing it.", 409);
  if (!row?.report_id || !row.start_utc || !row.end_utc) return fail("Session not found.", 404);
  const current = toSession(row);
  if (!current.needsReview && current.endMs === endMs) return false;
  if (endMs <= current.startMs || endMs > now || endMs > (current.shiftStartMs ?? current.startMs) + MOBILE_SESSION_CAP_MS) {
    return fail("End time must be after the start, within 8 hours, and not in the future.", 400);
  }
  // Resolving a review can only confirm or shorten capped time, so it needs no edit permission.
  const latest = new Date(Math.max(endMs, Date.parse(row.end_utc))).toISOString();
  if (!current.needsReview && !(await canEditInterval(env, userId, row.start_utc, latest))) {
    return fail("your team manager controls timesheet adjustments", 403);
  }
  // Same replacement rule as dashboard edits. Inserting only while the old row
  // exists keeps concurrent retries from adding two replacements.
  await env.DB.batch([
    env.DB.prepare(`INSERT INTO sessions (id, start_utc, end_utc, start_reason, end_reason, timezone, user_id, edited_by, replaces_id)
      SELECT ?, start_utc, ?, 'manual', 'manual', timezone, user_id, ?, ? FROM sessions WHERE id = ? AND user_id = ?`)
      .bind(crypto.randomUUID(), new Date(endMs).toISOString(), userId, row.id, row.report_id, userId),
    env.DB.prepare("DELETE FROM sessions WHERE id = ? AND user_id = ?").bind(row.report_id, userId),
    env.DB.prepare("INSERT OR IGNORE INTO session_deletions (id, user_id, deleted_at) VALUES (?, ?, ?)")
      .bind(row.report_id, userId, new Date(now).toISOString()),
  ]);
  return true;
}

/** GET and POST /mobile/sessions for an authenticated, approved account. */
export async function handleMobileSessions(
  req: Request, env: Env, userId: string, now = Date.now(), announce: Announce = silent,
): Promise<Response> {
  if (req.method !== "GET" && req.method !== "POST") {
    return Response.json({ error: "method not allowed" }, { status: 405, headers: { Allow: "GET, POST" } });
  }
  const db = env.DB;
  const reads = replyReads(env, userId, now, new URL(req.url).searchParams.get("since"));
  const cap = capStatement(env, now, userId);
  // Statements run in order in one transaction, so each reply reads what its own change left behind.
  let change: D1PreparedStatement[] = [];
  let judge: (results: Rows<Record<string, unknown>>[]) => Response | boolean = () => false;
  if (req.method === "POST") {
    const body = await req.json<Record<string, unknown> | null>().catch(() => null);
    const id = body?.id;
    if (typeof id !== "string" || !UUID.test(id)) {
      await cap.run();
      return fail("id must be a UUID.", 400);
    }
    const trackingKey = `user:${userId}:tracking`;
    const tracking = db.prepare("SELECT value FROM settings WHERE key = ?").bind(trackingKey);
    const off = (rows: Rows<Record<string, unknown>>) => rows.results[0]?.value === "off";
    if (body?.action === "start") {
      const timezone = body.timezone;
      change = [
        db.prepare("SELECT 1 AS found FROM mobile_session WHERE user_id = ? AND id = ?").bind(userId, id),
        tracking,
        // The unique active index makes a second start a no-op, including a concurrent one.
        db.prepare(`INSERT OR IGNORE INTO mobile_session (id, user_id, start_ms, timezone)
          SELECT ?1, ?2, ?3, ?4 WHERE NOT EXISTS (SELECT 1 FROM sessions WHERE id = ?1)
            AND NOT EXISTS (SELECT 1 FROM session_deletions WHERE id = ?1)
            AND COALESCE((SELECT value FROM settings WHERE key = ?5), '') <> 'off'`)
          .bind(id, userId, now, isValidTimeZone(timezone) ? timezone : null, trackingKey),
        db.prepare("SELECT 1 AS running FROM mobile_session WHERE user_id = ? AND (id = ? OR end_ms IS NULL) LIMIT 1").bind(userId, id),
      ];
      judge = ([found, setting, added, running]) => {
        if (found.results.length) return false;
        if (off(setting)) return fail("Tracking is turned off. Resume tracking in the dashboard to start.", 409);
        return running.results.length ? added.meta.changes > 0 : fail("Session id is already in use.", 409);
      };
    } else if (body?.action === "stop") {
      change = [
        // Remember a stop that overtook its start, so the late start cannot begin recording.
        db.prepare("INSERT OR IGNORE INTO mobile_session (id, user_id, start_ms, end_ms) VALUES (?, ?, ?, ?)")
          .bind(id, userId, now, now),
        db.prepare("UPDATE mobile_session SET end_ms = COALESCE(paused_ms, max(start_ms, ?)) WHERE id = ? AND user_id = ? AND end_ms IS NULL")
          .bind(now, id, userId),
      ];
      judge = (results) => results.some((result) => result.meta.changes > 0);
    } else if (body?.action === "pause") {
      change = [db.prepare(`UPDATE mobile_session SET paused_ms = max(start_ms, ?)
        WHERE id = ? AND user_id = ? AND end_ms IS NULL AND paused_ms IS NULL`).bind(now, id, userId)];
      judge = ([paused]) => paused.meta.changes > 0;
    } else if (body?.action === "resume") {
      change = [
        tracking,
        db.prepare(`UPDATE mobile_session SET end_ms = paused_ms, resume_ms = max(paused_ms, ?), resumed_id = ?
          WHERE id = ? AND user_id = ? AND end_ms IS NULL AND paused_ms IS NOT NULL
            AND COALESCE((SELECT value FROM settings WHERE key = ?), '') <> 'off'`)
          .bind(now, crypto.randomUUID(), id, userId, trackingKey),
      ];
      judge = ([setting, resumed]) => off(setting) ? fail("Tracking is turned off.", 409) : resumed.meta.changes > 0;
    } else if (body?.action === "edit") {
      // Rare, and it reads before it decides what to write.
      await cap.run();
      const result = await edit(env, userId, id, body.endMs, now);
      if (result instanceof Response) return result;
      if (result) announce([userId], ["sessions"], { urgent: true, wake: userId });
      return reads.respond(await db.batch(reads.statements));
    } else {
      await cap.run();
      return fail("action must be start, pause, resume, stop, or edit.", 400);
    }
  }
  const results = await db.batch([cap, ...change, ...reads.statements]) as unknown as Rows<Record<string, unknown>>[];
  const result = judge(results.slice(1, 1 + change.length));
  if (result instanceof Response) return result;
  if (result) announce([userId], ["sessions"], { urgent: true, wake: userId });
  return reads.respond(results.slice(1 + change.length));
}
