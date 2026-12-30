import { closeLive, type Background } from "./live.js";
import { forgetSeen } from "./tokens.js";
import { dutyDetails } from "./tzav8.js";
import type { Env, SessionUser } from "./types.js";

/** JSON dump of cloud sessions + activity for GDPR-style portability. */
export async function handleDataExport(env: Env, user: SessionUser): Promise<Response> {
  const sessions = await env.DB.prepare(
    `SELECT id, start_utc, end_utc, start_reason, end_reason, timezone
       FROM sessions WHERE user_id = ? ORDER BY start_utc`,
  )
    .bind(user.id)
    .all();
  // Phone recordings as the server timed them, before any correction.
  const mobile = await env.DB.prepare(
    "SELECT id, start_ms, end_ms, capped, timezone FROM mobile_session WHERE user_id = ? ORDER BY start_ms",
  ).bind(user.id).all();
  const activity = await env.DB.prepare(
    `SELECT day, app, project, secs, updated_at FROM activity_day
      WHERE user_id = ? ORDER BY day, app, project`,
  ).bind(user.id).all();
  const body = {
    tzav8: await dutyDetails(env, user.id),
    exportedAt: new Date().toISOString(),
    user: { id: user.id, email: user.email },
    sessions: sessions.results ?? [],
    mobileSessions: mobile.results,
    activity: activity.results ?? [],
    projects: (await env.DB.prepare("SELECT * FROM projects WHERE owner_user_id=? OR created_by=? OR id IN (SELECT project_id FROM project_change WHERE user_id=? UNION SELECT project_id FROM project_override WHERE user_id=?)").bind(user.id,user.id,user.id,user.id).all()).results,
    project_change: (await env.DB.prepare("SELECT * FROM project_change WHERE user_id=?").bind(user.id).all()).results,
    project_override: (await env.DB.prepare("SELECT * FROM project_override WHERE user_id=?").bind(user.id).all()).results,
  };
  return new Response(JSON.stringify(body, null, 2), {
    status: 200,
    headers: {
      "content-type": "application/json",
      "content-disposition": `attachment; filename="clocked-export-${user.id.slice(0, 8)}.json"`,
    },
  });
}

/** Wipe product data for a user (sessions, activity, tokens, settings). */
export async function deleteUserClockedData(env: Env, userId: string, ctx?: Background): Promise<void> {
  const [, tokens] = await env.DB.batch([
    forgetSeen(env, "userId = ?", userId),
    env.DB.prepare("DELETE FROM api_token WHERE userId = ?").bind(userId),
    env.DB.prepare("DELETE FROM live_activity WHERE user_id = ?").bind(userId),
    env.DB.prepare("DELETE FROM device_push WHERE user_id = ?").bind(userId),
    env.DB.prepare("DELETE FROM project_change WHERE user_id = ?").bind(userId),
    env.DB.prepare("DELETE FROM project_override WHERE user_id = ?").bind(userId),
    env.DB.prepare("DELETE FROM projects WHERE owner_user_id = ?").bind(userId),
    env.DB.prepare("DELETE FROM tzav8 WHERE user_id = ?").bind(userId),
    env.DB.prepare("DELETE FROM mobile_session WHERE user_id = ?").bind(userId),
    env.DB.prepare("DELETE FROM sessions WHERE user_id = ?").bind(userId),
    env.DB.prepare("DELETE FROM user_settings WHERE userId = ?").bind(userId),
    env.DB.prepare("DELETE FROM settings WHERE instr(key, ?) = 1").bind(`user:${userId}:sent:`),
    env.DB.prepare("DELETE FROM session_deletions WHERE user_id = ?").bind(userId),
    env.DB.prepare("DELETE FROM activity_day WHERE user_id = ?").bind(userId),
  ]);
  if (tokens.meta.changes > 0) closeLive(env, ctx, userId, null);
}
