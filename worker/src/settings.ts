import type { Env } from "./types";
import { getPrimaryMembership } from "./memberships.js";

/** Read a value from the `settings` key/value table (null if unset). */
export async function getSetting(env: Env, key: string): Promise<string | null> {
  const row = await env.DB.prepare("SELECT value FROM settings WHERE key = ?")
    .bind(key)
    .first<{ value: string }>();
  return row?.value ?? null;
}

/** Upsert a value into the `settings` key/value table. */
export async function setSetting(env: Env, key: string, value: string): Promise<void> {
  await env.DB.prepare(
    `INSERT INTO settings (key, value) VALUES (?, ?)
     ON CONFLICT(key) DO UPDATE SET value = excluded.value`,
  )
    .bind(key, value)
    .run();
}

/** Real teams take precedence over legacy single-seat personal organizations. */
export async function orgIdForUser(env: Env, userId: string): Promise<string | null> {
  return (await getPrimaryMembership(env, userId))?.organizationId ?? null;
}
