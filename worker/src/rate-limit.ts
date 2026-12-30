// Rate limiting: D1-backed counters that hold across Cloudflare isolates.

/**
 * D1-backed fixed window shared across isolates. Fail-closed on DB errors
 * (prefer blocking abuse over unlimited traffic).
 */
export async function rateLimitAllowDurable(
  db: D1Database,
  key: string,
  max: number,
  windowMs: number,
): Promise<boolean> {
  const now = Date.now();
  const resetAt = now + windowMs;
  try {
    const row = await db
      .prepare(
        `INSERT INTO rate_limit (key, count, reset_at) VALUES (?1, 1, ?2)
         ON CONFLICT(key) DO UPDATE SET
           count = CASE WHEN rate_limit.reset_at <= ?3 THEN 1 ELSE rate_limit.count + 1 END,
           reset_at = CASE WHEN rate_limit.reset_at <= ?3 THEN ?2 ELSE rate_limit.reset_at END
         RETURNING count`,
      )
      .bind(key, resetAt, now)
      .first<{ count: number }>();
    return (row?.count ?? 1) <= max;
  } catch (e) {
    console.error("rateLimitAllowDurable error:", String((e as Error)?.message ?? e));
    return false;
  }
}

/** Forget finished windows. A key without a row starts a new window, as an expired one does. */
export async function pruneRateLimits(db: D1Database, now = Date.now()): Promise<void> {
  await db.prepare("DELETE FROM rate_limit WHERE reset_at <= ?").bind(now).run();
}

/** Client IP from CF / standard proxy headers, else "unknown". */
export function clientIp(req: Request): string {
  return (
    req.headers.get("cf-connecting-ip") ||
    req.headers.get("x-forwarded-for")?.split(",")[0]?.trim() ||
    "unknown"
  );
}
