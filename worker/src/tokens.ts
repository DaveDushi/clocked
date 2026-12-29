import { setSetting } from "./settings.js";
import type { Env } from "./types";

// Per-account Bearer tokens for desktop sync. The full secret is shown once at
// create/rotate; only a SHA-256 hash is stored (plus a short prefix for the UI).
// Legacy rows that still store plaintext in `token` are upgraded on first use.

const TOKEN_BYTES = 24; // 192-bit

function b64url(bytes: Uint8Array): string {
  const s = btoa(String.fromCharCode(...bytes));
  return s.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/** Mint a fresh, unguessable token (e.g. "clk_9fT2...") */
export function generateToken(): string {
  return "clk_" + b64url(crypto.getRandomValues(new Uint8Array(TOKEN_BYTES)));
}

/** SHA-256 hex of the raw token (lookup key). */
export async function hashToken(token: string): Promise<string> {
  const buf = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token));
  return [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** UI prefix: "clk_" + first 8 chars of the secret body (not enough to auth). */
export function tokenPrefix(token: string): string {
  if (token.startsWith("clk_") && token.length > 12) return token.slice(0, 12) + "…";
  return token.slice(0, 8) + "…";
}

export interface TokenView {
  /** Full secret — only set when newly minted. */
  token: string | null;
  /** Safe-to-display prefix. */
  prefix: string | null;
  /** True when a token row exists for this user. */
  exists: boolean;
  /** True when `token` was just created and must be copied now. */
  created: boolean;
  /** Stable, non-secret identifier used for per-device revocation. */
  id: string;
  /** User-visible device name. */
  name: string;
}

export interface TokenSummary {
  id: string;
  name: string;
  prefix: string;
  createdAt: string;
  /** Whether an app has used this token. Set when listing. */
  connected?: boolean;
  /** When an app last used it, once it has synced with a server that records this. */
  lastSync?: string | null;
}

export const MAX_DEVICE_TOKENS = 20;
export const MAX_DEVICE_NAME_LENGTH = 64;

/** Validate and normalize a dashboard-provided device name. */
export function normalizeDeviceName(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const name = value.trim().replace(/\s+/g, " ");
  if (!name || name.length > MAX_DEVICE_NAME_LENGTH || /[\u0000-\u001f\u007f<>]/.test(name)) {
    return null;
  }
  return name;
}

async function insertHashed(
  env: Env,
  userId: string,
  token: string,
  name: string,
  id: string = crypto.randomUUID(),
): Promise<TokenSummary> {
  const tokenHash = await hashToken(token);
  const prefix = tokenPrefix(token);
  const createdAt = new Date().toISOString();
  await env.DB.prepare(
    `INSERT INTO api_token (token, token_hash, token_prefix, userId, createdAt, id, name)
     VALUES (?, ?, ?, ?, ?, ?, ?)`,
  )
    .bind(`h:${tokenHash}`, tokenHash, prefix, userId, createdAt, id, name)
    .run();
  return { id, name, prefix, createdAt };
}

/**
 * Ensure the user has a token. Returns the full secret only when minting;
 * existing tokens are never re-read (only the prefix is returned).
 */
export async function getOrCreateToken(env: Env, userId: string): Promise<TokenView> {
  const row = await env.DB.prepare(
    `SELECT token, token_hash, token_prefix, id, name
       FROM api_token WHERE userId = ? ORDER BY createdAt LIMIT 1`,
  )
    .bind(userId)
    .first<{
      token: string;
      token_hash: string | null;
      token_prefix: string | null;
      id: string;
      name: string | null;
    }>();

  if (row) {
    // Legacy plaintext still in `token` (no hash yet) — do not return it again.
    const prefix =
      row.token_prefix ||
      (row.token.startsWith("clk_") ? tokenPrefix(row.token) : row.token.slice(0, 8) + "…");
    return {
      token: null,
      prefix,
      exists: true,
      created: false,
      id: row.id,
      name: row.name || "Existing device",
    };
  }

  const token = generateToken();
  const summary = await insertHashed(env, userId, token, "First device");
  return { token, ...summary, exists: true, created: true };
}

/** List all device tokens without ever returning their full secrets. */
export async function listTokens(env: Env, userId: string): Promise<TokenSummary[]> {
  const result = await env.DB.prepare(
    `SELECT id, COALESCE(name, 'Existing device') AS name,
            COALESCE(token_prefix, substr(token, 1, 12) || '…') AS prefix,
            createdAt,
            (SELECT value FROM settings WHERE key = 'device:' || api_token.id || ':connected') AS seen
       FROM api_token WHERE userId = ? ORDER BY createdAt, id`,
  )
    .bind(userId)
    .all<Omit<TokenSummary, "connected" | "lastSync"> & { seen: string | null }>();
  return (result.results ?? []).map(({ seen, ...row }) => ({
    ...row, connected: seen !== null, lastSync: seen && seen.includes("T") ? seen : null,
  }));
}

/** Mint an additional device token without changing any existing token. */
export async function mintToken(env: Env, userId: string, name: string): Promise<TokenView> {
  const token = generateToken();
  const summary = await insertHashed(env, userId, token, name);
  return { token, ...summary, exists: true, created: true };
}

/**
 * Forget the push tokens of a revoked device, or of the whole account. Only
 * tidies up: rows without a device token are never sent to.
 */
export async function forgetActivities(env: Env, userId: string, deviceId: string | null): Promise<void> {
  try {
    await env.DB.prepare("DELETE FROM live_activity WHERE user_id = ?1 AND (?2 IS NULL OR device_id = ?2)").bind(userId, deviceId).run();
  } catch (e) {
    console.error("activity cleanup failed:", String((e as Error)?.message ?? e));
  }
}

/** Revoke one device token owned by this user. */
export async function revokeToken(env: Env, userId: string, id: string): Promise<boolean> {
  const result = await env.DB.prepare("DELETE FROM api_token WHERE userId = ? AND id = ?")
    .bind(userId, id)
    .run();
  if (!result.meta.changes) return false;
  await forgetActivities(env, userId, id);
  return true;
}

/** Revoke existing token(s) and issue a new one (full secret returned once). */
export async function rotateToken(env: Env, userId: string): Promise<TokenView> {
  await env.DB.prepare("DELETE FROM api_token WHERE userId = ?").bind(userId).run();
  await forgetActivities(env, userId, null);
  const token = generateToken();
  const summary = await insertHashed(env, userId, token, "Regenerated device");
  return { token, ...summary, exists: true, created: true };
}

export interface TokenOwner { userId: string; deviceId: string }

const SEEN_INTERVAL_MS = 10 * 60_000;

/** Record that a device used its token, at most every ten minutes. */
async function markSeen(env: Env, deviceId: string, seen: string | null): Promise<void> {
  // Older servers stored "1", which is not a date and counts as due.
  if (seen && Date.now() - Date.parse(seen) < SEEN_INTERVAL_MS) return;
  await setSetting(env, `device:${deviceId}:connected`, new Date().toISOString());
}

export async function userIdForToken(env: Env, token: string): Promise<string | null> {
  return (await tokenOwner(env, token))?.userId ?? null;
}

/**
 * Resolve a raw Bearer token value to its owning account and device, or null.
 * Supports hashed rows and legacy plaintext; upgrades legacy on hit.
 */
export async function tokenOwner(env: Env, token: string): Promise<TokenOwner | null> {
  if (!token || token.length < 8) return null;

  const tokenHash = await hashToken(token);

  const findByHash = () => env.DB.prepare(
    `SELECT userId, id, (SELECT value FROM settings WHERE key = 'device:' || api_token.id || ':connected') AS seen
       FROM api_token WHERE token_hash = ? LIMIT 1`,
  )
    .bind(tokenHash)
    .first<{ userId: string; id: string; seen: string | null }>();
  let owner = await findByHash();
  if (!owner) {
    // Upgrade a legacy plaintext row in place, so one revoked meanwhile stays
    // revoked. Looking again also finds a row another request just upgraded.
    await env.DB.prepare(
      `UPDATE api_token SET token = ?, token_hash = ?, token_prefix = ?, name = COALESCE(NULLIF(name, ''), 'Existing device')
        WHERE token = ? AND token_hash IS NULL`,
    ).bind(`h:${tokenHash}`, tokenHash, tokenPrefix(token), token).run();
    owner = await findByHash();
  }
  if (!owner) return null;
  await markSeen(env, owner.id, owner.seen);
  return { userId: owner.userId, deviceId: owner.id };
}
