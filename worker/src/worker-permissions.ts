import type { Env } from "./types";
import { silent, type Announce } from "./live.js";
import { getPrimaryMembership, isManagerOf, isManagerRole, type PrimaryMembership } from "./memberships.js";
import { getSetting, setSetting } from "./settings.js";

export type WorkerEditPermission = "full" | "add_only" | "none";

function isWorkerEditPermission(value: unknown): value is WorkerEditPermission {
  return value === "full" || value === "add_only" || value === "none";
}

export async function getWorkerEditPermission(env: Env, organizationId: string): Promise<WorkerEditPermission> {
  const value = await getSetting(env, `org:${organizationId}:worker_edit_permission`);
  return isWorkerEditPermission(value) ? value : "none";
}

export async function getSelfEditPermission(env: Env, userId: string): Promise<WorkerEditPermission> {
  const membership = await getPrimaryMembership(env, userId);
  if (!membership || isManagerRole(membership.role)) return "full";
  return getWorkerEditPermission(env, membership.organizationId);
}

export function canMutateSessions(permission: WorkerEditPermission, method: string): boolean {
  return permission === "full" || (permission === "add_only" && method === "POST");
}

export async function teamDutyEnabled(env: Env, organizationId: string) {
  return (await getSetting(env, "org:" + organizationId + ":tzav8")) === "1";
}

/** Without a team, `membership` is the primary one; undefined looks it up and null means there is none. */
export async function dutyEnabled(env: Env, userId: string, organizationId?: string, membership?: PrimaryMembership | null) {
  if (organizationId) return teamDutyEnabled(env, organizationId);
  const primary = membership === undefined ? await getPrimaryMembership(env, userId) : membership;
  return !primary || (primary.plan === "single" && isManagerRole(primary.role)) || teamDutyEnabled(env, primary.organizationId);
}

export async function handleWorkerPermissions(req: Request, env: Env, actorId: string, announce: Announce = silent): Promise<Response> {
  const organizationId = new URL(req.url).searchParams.get("organizationId") ?? "";
  if (!(await isManagerOf(env, actorId, organizationId))) return Response.json({ error: "forbidden" }, { status: 403 });
  if (req.method !== "GET" && req.method !== "POST") {
    return Response.json({ error: "method not allowed" }, { status: 405, headers: { Allow: "GET, POST" } });
  }
  if (req.method === "POST") {
    const body: unknown = await req.json().catch(() => null);
    if (!body || typeof body !== "object" || !("permission" in body) || !isWorkerEditPermission(body.permission)) {
      return Response.json({ error: "Choose complete control, add only, or none." }, { status: 400 });
    }
    if ("tzav8Enabled" in body) {
      if (typeof body.tzav8Enabled !== "boolean") return Response.json({ error: "Invalid Tzav 8 setting." }, { status: 400 });
      await setSetting(env, "org:" + organizationId + ":tzav8", body.tzav8Enabled ? "1" : "0");
    }
    await setSetting(env, `org:${organizationId}:worker_edit_permission`, body.permission);
    // Reserve duty appears in timesheets, so turning it on or off changes them too.
    announce({ team: organizationId }, "tzav8Enabled" in body ? ["policy", "sessions"] : ["policy"], { push: false });
  }
  return Response.json({ permission: await getWorkerEditPermission(env, organizationId), ...(await teamDutyEnabled(env, organizationId) ? { tzav8Enabled: true } : {}) });
}
