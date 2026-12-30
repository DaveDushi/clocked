import { clientIp, rateLimitAllowDurable } from "./rate-limit.js";
import { MIN_TOKEN_LENGTH, tokenOwner, type TokenOwner } from "./tokens.js";
import type { Env } from "./types";

const MINUTE_MS = 60_000;
/** Unknown tokens accepted from one address each minute on routes without their own address limit. */
export const MAX_UNKNOWN_TOKENS = 120;

export interface DeviceRules {
  /** Requests a minute from one address, counted before the token is read. */
  ipLimit?: { key: string; max: number };
  /** Requests a minute from one account, counted before approval is checked. */
  userLimit?: { key: string; max: number };
  /** Also accept the token alone, without "Bearer". */
  bareToken?: boolean;
  /**
   * How to refuse an account that is waiting for approval. The desktop app deletes queued
   * project switches on a 403 and keeps them on a 401, so project routes answer 401.
   */
  pending?: 401 | 403;
}

const refuse = (error: string, status: number) =>
  Response.json({ error }, { status, headers: { "cache-control": "no-store" } });

/** The token from `Authorization: Bearer <token>`, or null. */
export function bearerToken(req: Request): string | null {
  return /^Bearer\s+(\S+)$/i.exec(req.headers.get("authorization") ?? "")?.[1] ?? null;
}

/** The device that sent this request, or the response that refuses it. A 401 without `pending` means the token is unknown. */
export async function requireDevice(
  req: Request, env: Env, { ipLimit, userLimit, bareToken = false, pending = 403 }: DeviceRules = {},
): Promise<TokenOwner | Response> {
  const ip = clientIp(req);
  const allow = (key: string, max: number) => rateLimitAllowDurable(env.DB, key, max, MINUTE_MS);
  if (ipLimit && !(await allow(ipLimit.key + ip, ipLimit.max))) return refuse("too many requests", 429);

  const token = bearerToken(req) ?? (bareToken ? req.headers.get("authorization") : null);
  if (!token || token.length < MIN_TOKEN_LENGTH) return refuse("unauthorized", 401);
  const owner = await tokenOwner(env, token);
  if (!owner) {
    // Counted after the lookup, so a signed-in device never pays for another one at its address.
    const allowed = ipLimit || await allow("unknown-token:" + ip, MAX_UNKNOWN_TOKENS);
    return allowed ? refuse("unauthorized", 401) : refuse("too many requests", 429);
  }
  if (userLimit && !(await allow(userLimit.key + owner.userId, userLimit.max))) return refuse("too many requests", 429);
  if (!owner.approved) return pending === 401 ? refuse("unauthorized", 401) : refuse("account pending approval", 403);
  return owner;
}
