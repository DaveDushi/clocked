import { isApproved } from "./approval.js";
import { bearerToken } from "./device-auth.js";
import { closeLive, type Background } from "./live.js";
import { clientIp, rateLimitAllowDurable } from "./rate-limit.js";
import { timingSafeEqual } from "./security.js";
import { forgetActivities, forgetSeen, generateToken, hashToken, MAX_DEVICE_TOKENS, normalizeDeviceName, tokenPrefix } from "./tokens.js";
import type { Env } from "./types";

// App sign-in: the browser confirms the account and gets a one-time code, and
// the app swaps that code plus its PKCE verifier for a normal device token.
// The iPhone gets its code through a URL scheme, desktop apps through a listener
// on 127.0.0.1, so the code only ever reaches the computer the browser runs on.
// Codes live in better-auth's `verification` table, which already has expiry.

const CALLBACK = "com.easytomanage.clocked://signin";
const CODE_TTL_MS = 2 * 60_000;
type Client = "mobile" | "desktop";
const B64URL_256 = /^[A-Za-z0-9_-]{43}$/;

function b64url(bytes: Uint8Array): string {
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function reply(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });
}

async function fields(req: Request): Promise<Record<string, unknown>> {
  const body: unknown = await req.json().catch(() => null);
  return body && typeof body === "object" ? body as Record<string, unknown> : {};
}

const isKey = (value: unknown): value is string => typeof value === "string" && B64URL_256.test(value);
const limitReached = () => reply({ error: `device token limit reached (${MAX_DEVICE_TOKENS})` }, 409);

/** POST /api/mobile/pair. The caller has checked origin, session and approval. */
export const handleMobilePair = (req: Request, env: Env, userId: string, now?: number) =>
  pair("mobile", req, env, userId, now);

/** POST /api/desktop/pair. The caller has checked origin, session and approval. */
export const handleDesktopPair = (req: Request, env: Env, userId: string, now?: number) =>
  pair("desktop", req, env, userId, now);

async function pair(client: Client, req: Request, env: Env, userId: string, now = Date.now()): Promise<Response> {
  if (!(await rateLimitAllowDurable(env.DB, `${client}-pair:${userId}`, 10, 60 * 60_000))) {
    return reply({ error: "too many requests" }, 429);
  }
  const { state, challenge, port } = await fields(req);
  const validPort = Number.isInteger(port) && Number(port) >= 1024 && Number(port) <= 65535;
  if (!isKey(state) || !isKey(challenge) || (client === "desktop" && !validPort)) {
    return reply({ error: "invalid sign-in request" }, 400);
  }
  const devices = await env.DB.prepare("SELECT count(*) AS n FROM api_token WHERE userId = ?")
    .bind(userId).first<{ n: number }>();
  if ((devices?.n ?? 0) >= MAX_DEVICE_TOKENS) return limitReached();

  const code = b64url(crypto.getRandomValues(new Uint8Array(32)));
  const at = new Date(now).toISOString();
  await env.DB.prepare(
    "INSERT INTO verification (id, identifier, value, expiresAt, createdAt, updatedAt) VALUES (?, ?, ?, ?, ?, ?)",
  ).bind(crypto.randomUUID(), `${client}-pair:${await hashToken(code)}`, JSON.stringify({ userId, challenge }),
    new Date(now + CODE_TTL_MS).toISOString(), at, at).run();
  const callback = client === "desktop" ? `http://127.0.0.1:${port}/signin` : CALLBACK;
  return reply({ url: `${callback}?code=${code}&state=${state}` });
}

/** POST /mobile/exchange. Any attempt with a live code uses it up. */
export const handleMobileExchange = (req: Request, env: Env, now?: number) => exchange("mobile", req, env, now);

/** POST /desktop/exchange. Also takes the computer's name, shown in the device list. */
export const handleDesktopExchange = (req: Request, env: Env, now?: number) => exchange("desktop", req, env, now);

async function exchange(client: Client, req: Request, env: Env, now = Date.now()): Promise<Response> {
  if (!(await rateLimitAllowDurable(env.DB, `${client}-exchange:${clientIp(req)}`, 30, 10 * 60_000))) {
    return reply({ error: "too many requests" }, 429);
  }
  const { code, verifier, name } = await fields(req);
  const invalid = () => reply({ error: "invalid or expired code" }, 400);
  if (!isKey(code) || !isKey(verifier)) return invalid();
  const row = await env.DB.prepare("DELETE FROM verification WHERE identifier = ? AND expiresAt > ? RETURNING value")
    .bind(`${client}-pair:${await hashToken(code)}`, new Date(now).toISOString()).first<{ value: string }>();
  if (!row) return invalid();
  const { userId, challenge } = JSON.parse(row.value) as { userId: string; challenge: string };
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier));
  if (!timingSafeEqual(b64url(new Uint8Array(digest)), challenge)) return invalid();

  const user = await env.DB.prepare("SELECT name, email, emailVerified FROM user WHERE id = ?")
    .bind(userId).first<{ name: string | null; email: string; emailVerified: number }>();
  if (!user) return invalid();
  if (!user.emailVerified || !(await isApproved(env, userId))) {
    return reply({ error: "account pending approval" }, 403);
  }

  const token = generateToken();
  const hash = await hashToken(token);
  // The limit is part of the insert so simultaneous exchanges cannot pass it.
  const added = await env.DB.prepare(
    `INSERT INTO api_token (token, token_hash, token_prefix, userId, createdAt, id, name)
     SELECT ?, ?, ?, ?, ?, ?, ?
     WHERE (SELECT count(*) FROM api_token WHERE userId = ?) < ?`,
  ).bind(`h:${hash}`, hash, tokenPrefix(token), userId, new Date(now).toISOString(), crypto.randomUUID(),
    client === "mobile" ? "iPhone" : normalizeDeviceName(name) ?? "Computer", userId, MAX_DEVICE_TOKENS).run();
  if (!added.meta.changes) return limitReached();
  return reply({ token, email: user.email, name: user.name ?? "" });
}

/** POST /mobile/disconnect. Repeating it succeeds, so the app can retry safely. */
export async function handleMobileDisconnect(req: Request, env: Env, ctx?: Background): Promise<Response> {
  if (!(await rateLimitAllowDurable(env.DB, `mobile-disconnect:${clientIp(req)}`, 30, 60_000))) {
    return reply({ error: "too many requests" }, 429);
  }
  const token = bearerToken(req);
  if (!token) return reply({ error: "unauthorized" }, 401);
  // Rows without a hash are legacy tokens still stored as plaintext.
  const match = "token_hash = ? OR (token_hash IS NULL AND token = ?)", tokenHash = await hashToken(token);
  const [, { results: [revoked] }] = await env.DB.batch<{ id: string; userId: string }>([
    forgetSeen(env, match, tokenHash, token),
    env.DB.prepare(`DELETE FROM api_token WHERE ${match} RETURNING id, userId`).bind(tokenHash, token),
  ]);
  if (revoked) {
    closeLive(env, ctx, revoked.userId, revoked.id);
    await forgetActivities(env, revoked.userId, revoked.id);
  }
  return new Response(null, { status: 204, headers: { "cache-control": "no-store" } });
}
