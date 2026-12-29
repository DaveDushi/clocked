// D1Database and the Workers runtime types are ambient globals
// provided by @cloudflare/workers-types (see tsconfig "types").
import type { EmailEnvironment } from "./email-provider";
import type { LiveAccount } from "./live-account";

export interface Env extends EmailEnvironment {
  DB: D1Database;
  /** Live connections, one object per account. Without it live sync is off. */
  LIVE?: DurableObjectNamespace<LiveAccount>;
  /** APNs signing key (.p8 contents) and its ids. Lock Screen updates are off unless all three are set. */
  APNS_KEY?: string;
  APNS_KEY_ID?: string;
  APNS_TEAM_ID?: string;
  /** Replaces Apple's hosts. Tests only. */
  APNS_HOST?: string;
  /**
   * Legacy global Bearer for unattributed ingest (wrangler secret).
   * Only honored when ALLOW_LEGACY_BEARER_TOKEN is "true"/"1". Prefer per-account clk_ tokens.
   */
  BEARER_TOKEN?: string;
  /** Opt-in: allow BEARER_TOKEN to authenticate POST /sessions (default off). */
  ALLOW_LEGACY_BEARER_TOKEN?: string;
  /** IANA timezone used for report day names and calendar boundaries. */
  REPORT_TZ: string;
  /** Default timesheet recipient; overridden by the `mail_to` setting if set. */
  MAIL_TO: string;
  /** better-auth signing secret (wrangler secret). */
  BETTER_AUTH_SECRET: string;
  /** Public base URL of this worker, e.g. https://clocked-worker.<sub>.workers.dev */
  BETTER_AUTH_URL: string;
  /** Google OAuth client credentials (wrangler secrets). Optional — Google
   * sign-in is only enabled when both are set. */
  GOOGLE_CLIENT_ID?: string;
  GOOGLE_CLIENT_SECRET?: string;
  /**
   * Optional X (Twitter) user-context OAuth 1.0a credentials for the marketing agent.
   * When all four are set, the agent may post at most once every 3 days.
   */
  X_API_KEY?: string;
  X_API_SECRET?: string;
  X_ACCESS_TOKEN?: string;
  X_ACCESS_TOKEN_SECRET?: string;
  /** Optional bearer for POST /api/marketing/run (manual trigger). */
  MARKETING_AGENT_SECRET?: string;
}

export interface SessionIn {
  id: string;
  start_utc: string;
  end_utc: string;
  start_reason?: string | null;
  end_reason?: string | null;
  /** IANA timezone active on the device when the session began. */
  timezone?: string | null;
}
