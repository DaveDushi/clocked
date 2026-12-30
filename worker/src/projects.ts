import type { Env } from "./types";
import { silent, type Announce } from "./live.js";
import { isManagerRole } from "./memberships.js";
import { workState } from "./work-teams.js";

type Project = { id: string; name: string; color: string; archivedAt: number | null };
type Input = Record<string, unknown>;
const error = (message: string, status = 400) => Response.json({ error: message }, { status });
const validId = (id: unknown): id is string => typeof id === "string" && !!id.trim() && id.length <= 128;
const timestamp = (n: unknown): n is number => typeof n === "number" && Number.isSafeInteger(n) && n >= 0 && n <= 8640000000000000;

export async function includeTeamProjects(env: Env, org: string) {
  return !!(await env.DB.prepare("SELECT include_projects_in_reports AS enabled FROM org_settings WHERE organizationId=?")
    .bind(org).first<{enabled:number}>())?.enabled;
}

async function listProjects(env: Env, userId: string, scope: string) {
  return (await env.DB.prepare(
    "SELECT id,name,color,archived_at AS archivedAt FROM projects WHERE owner_user_id IS ? AND organization_id IS ? ORDER BY name COLLATE NOCASE"
  ).bind(scope ? null : userId,scope || null).all<Project>()).results;
}

async function currentProject(env: Env, userId: string, scope: string) {
  return (await env.DB.prepare(
    "SELECT p.id FROM project_change c LEFT JOIN projects p ON p.id=c.project_id AND p.archived_at IS NULL WHERE c.user_id=? AND c.organization_id IS ? ORDER BY coalesce(c.order_ms,c.at_ms) DESC,c.created_at DESC,c.id DESC LIMIT 1"
  ).bind(userId,scope || null).first<{id:string|null}>())?.id ?? null;
}

/** The active workspace's projects, as GET /mobile/projects would list them. */
export async function activeProjects(env: Env, userId: string) {
  const { teams, active: scope } = await workState(env, userId);
  if (scope && !teams.some(t => t.id === scope)) return { projects: [], activeProjectId: null };
  return { scope, projects: await listProjects(env,userId,scope), activeProjectId: await currentProject(env,userId,scope) };
}

export async function handleProjects(req: Request, env: Env, userId: string, announce: Announce = silent) {
  const url = new URL(req.url);
  const [, client, , action, ...extra] = url.pathname.split("/");
  if (extra.length) return error("Unknown endpoint",404);
  const teamSettings = url.pathname === "/api/team/projects-settings";
  const db = env.DB;
  const { teams, active } = await workState(env, userId);
  const now = Date.now();
  const scopes = new Map([["", { name: "Personal", canArchive: true }], ...teams.map(t =>
    [t.id, { name: t.name, canArchive: isManagerRole(t.role) }] as const)]);
  const settings = async (scope: string) => {
    const row = scope ? await db.prepare("SELECT members_can_create_projects AS createAllowed, include_projects_in_reports AS reports FROM org_settings WHERE organizationId=?")
      .bind(scope).first<{createAllowed:number; reports:number}>() : null;
    return { membersCanCreateProjects: row?.createAllowed !== 0, includeProjectsInReports: !!row?.reports };
  };
  const current = (scope: string) => currentProject(env,userId,scope);
  const list = (scope: string) => listProjects(env,userId,scope);
  const affected = (scope: string) => scope ? { team:scope } : [userId];
  const toggle = (enabled: boolean) => db.prepare("INSERT INTO user_settings(userId,projects_enabled) VALUES(?,?) ON CONFLICT(userId) DO UPDATE SET projects_enabled=excluded.projects_enabled")
    .bind(userId,Number(enabled));
  // A device's clock may be wrong, so newer clients also say when they sent the
  // request. The gap between their two times is how long ago the switch was made.
  // `after` is the switch the device recorded just before this one, which keeps
  // its own order however long each upload takes. A fast clock's times are kept so
  // they match its sessions, but only up to ten minutes ahead: every later switch
  // has to follow them.
  const change = (id: string, scope: string, project: string|null, at: number, sent?: number, after?: string) =>
    db.prepare(`WITH mine AS (SELECT id,at_ms,created_at,coalesce(order_ms,at_ms) AS o FROM project_change WHERE user_id=?1 AND organization_id IS ?2),
        placed AS (SELECT max(?3,coalesce((SELECT o+1 FROM mine WHERE id=?4),0)) AS o)
      INSERT INTO project_change(id,user_id,organization_id,at_ms,order_ms,project_id,created_at)
      SELECT ?5,?1,?2,min(
          max(min(?6,?9),coalesce((SELECT at_ms FROM mine WHERE mine.o<=placed.o ORDER BY mine.o DESC,created_at DESC,id DESC LIMIT 1),0)),
          coalesce((SELECT at_ms FROM mine WHERE mine.o>placed.o ORDER BY mine.o,created_at,id LIMIT 1),8640000000000000)),
        o,?7,?8 FROM placed WHERE true ON CONFLICT(id) DO NOTHING`)
      .bind(userId,scope || null,sent === undefined ? Math.min(now,at) : now - Math.max(0,sent - at),
        after ?? null,id,at,project,now,sent === undefined ? now : now + 10 * 60e3);
  if (req.method === "GET" && !action) {
    const enabled = !!(await db.prepare("SELECT projects_enabled AS enabled FROM user_settings WHERE userId=?").bind(userId).first<{enabled:number}>())?.enabled;
    const result = await Promise.all([...scopes].map(async ([scope, info]) => ({
      scope, ...info, canCreate: info.canArchive || (await settings(scope)).membersCanCreateProjects,
      activeProjectId: await current(scope),
      projects: (await list(scope)).filter(p => p.archivedAt === null || url.searchParams.get("includeArchived") === "1"),
    })));
    return Response.json({ enabled, activeScope: active, activeProjectId: result.find(s => s.scope === active)?.activeProjectId ?? null, scopes: result });
  }
  if (teamSettings && req.method === "GET") {
    const org = url.searchParams.get("organizationId") ?? "";
    if (!org || !scopes.get(org)?.canArchive) return error("Manager access required",403);
    return Response.json(await settings(org));
  }
  if (!["POST","PATCH"].includes(req.method) || !req.headers.get("content-type")?.includes("application/json")) return error("Expected JSON");
  const b = await req.json<Input>().catch(() => null);
  if (!b || typeof b !== "object" || Array.isArray(b)) return error("Invalid request");
  if (req.method === "POST" && action === "enabled" && client !== "mobile") {
    if (typeof b.enabled !== "boolean") return error("Expected enabled");
    await toggle(b.enabled).run();
    announce([userId],["projects"]);
    return Response.json({ ok:true, enabled:b.enabled });
  }
  if (teamSettings && req.method === "POST") {
    const org = url.searchParams.get("organizationId") || b.organizationId;
    if (!validId(org) || !scopes.get(org)?.canArchive) return error("Manager access required",403);
    const { membersCanCreateProjects: create, includeProjectsInReports: reports } = b;
    if ([create,reports].some(v => v !== undefined && typeof v !== "boolean")) return error("Expected boolean settings");
    await db.prepare(`INSERT INTO org_settings(organizationId,members_can_create_projects,include_projects_in_reports)
      VALUES(?,coalesce(?,1),coalesce(?,0)) ON CONFLICT(organizationId) DO UPDATE SET
      members_can_create_projects=coalesce(?,members_can_create_projects),include_projects_in_reports=coalesce(?,include_projects_in_reports)`)
      .bind(org,...[create,reports,create,reports].map(v => v === undefined ? null : Number(v))).run();
    announce({team:org},["projects"]);
    return Response.json(await settings(org));
  }
  const validProject = async (scope: string, id: unknown) => id === null || (validId(id) &&
    !!await db.prepare("SELECT 1 FROM projects WHERE id=? AND owner_user_id IS ? AND organization_id IS ? AND archived_at IS NULL")
      .bind(id,scope ? null : userId,scope || null).first());
  if (req.method === "POST" && action === "switch") {
    const items = b.changes === undefined ? [b] : b.changes;
    if (!Array.isArray(items)) return error("Invalid changes");
    const accepted: string[] = [], writes: D1PreparedStatement[] = [];
    // A retry may arrive after a project was archived. Acknowledge a
    // previously saved switch without writing it again or reviving the label.
    const savedSwitches = async (ids: string[]) => new Map((await db.prepare("SELECT id,user_id,organization_id,project_id FROM project_change WHERE id IN (SELECT value FROM json_each(?))")
      .bind(JSON.stringify(ids)).all<{id:string;user_id:string;organization_id:string|null;project_id:string|null}>()).results.map(row => [row.id,row]));
    const seen = await savedSwitches(items.map(item => item?.id).filter(validId));
    const available = new Map<string,Set<string>>();
    const sentAtMs = b.sentAtMs;
    if (sentAtMs !== undefined && !timestamp(sentAtMs)) return error("Invalid switch");
    let last = active;
    for (const [index, item] of items.entries()) {
      if (!item || typeof item !== "object") return error("Invalid switch");
      const { id = crypto.randomUUID(), scope = active, atMs = now, projectId, afterId } = item;
      if (!scopes.has(scope)) return error("Unknown scope",403);
      if (!validId(id) || !timestamp(atMs) || (afterId != null && !validId(afterId))) return error("Invalid switch");
      const previous = seen.get(id);
      if (previous) {
        if (previous.user_id !== userId || previous.project_id !== projectId || (previous.organization_id ?? "") !== scope) return error("Conflicting switch id",409);
      } else {
        if (projectId !== null) {
          if (!available.has(scope)) available.set(scope,new Set((await list(scope)).filter(p => p.archivedAt === null).map(p => p.id)));
          if (!available.get(scope)!.has(projectId)) return error("Invalid switch");
        }
        // Without `sentAtMs`, a fast clock can put several of these in the future. Capping them all at `now` would lose their order.
        writes.push(sentAtMs === undefined || item.atMs === undefined ? change(id,scope,projectId,Math.min(atMs,now - (items.length - 1 - index)))
          : change(id,scope,projectId,atMs,sentAtMs,afterId ?? undefined));
        seen.set(id,{id,user_id:userId,organization_id:scope || null,project_id:projectId});
      }
      accepted.push(id);
      last = scope;
    }
    if (writes.length) {
      const wrote = (await db.batch(writes)).map(result => result.meta.changes > 0);
      if (wrote.includes(true)) announce([userId],["projects"],{urgent:true,wake:userId});
      if (wrote.includes(false)) {
        // Someone saved one of these ids since the check above. Our own retry is fine.
        const stored = await savedSwitches(accepted);
        const same = (id: string) => {
          const sent = seen.get(id)!, kept = stored.get(id);
          return kept?.user_id === sent.user_id && kept.project_id === sent.project_id && kept.organization_id === sent.organization_id;
        };
        if (!accepted.every(same)) return error("Conflicting switch id",409);
      }
    }
    return Response.json({ ok:true, accepted, activeProjectId:await current(last) });
  }
  if (teamSettings) return error("Method not allowed",405);
  if (req.method === "PATCH" && action) {
    const row = await db.prepare("SELECT owner_user_id AS owner, organization_id AS org FROM projects WHERE id=?").bind(action).first<{owner:string|null;org:string|null}>();
    if (!row || (!row.org && row.owner !== userId)) return error("Unknown project",404);
    b.scope = row.org ?? "";
  }
  const { scope = active } = b;
  if (typeof scope !== "string" || !scopes.has(scope)) return error("Unknown scope",403);
  const manager = scopes.get(scope)!.canArchive;
  if (req.method === "POST" && action === "override" && client === "api") {
    const { startMs, endMs, projectId, targetUserId = userId } = b;
    if (!timestamp(startMs) || !timestamp(endMs) || endMs <= startMs || !await validProject(scope,projectId)) return error("Invalid assignment");
    if (!validId(targetUserId) || (targetUserId !== userId && (!scope || !manager ||
      !await db.prepare("SELECT 1 FROM work_member WHERE organizationId=? AND userId=?").bind(scope,targetUserId).first()))) return error("Cannot edit this member",403);
    const id = crypto.randomUUID();
    await db.prepare("INSERT INTO project_override(id,user_id,organization_id,start_ms,end_ms,project_id,created_by,created_at) VALUES(?,?,?,?,?,?,?,?)")
      .bind(id,targetUserId,scope || null,startMs,endMs,projectId,userId,now).run();
    announce([targetUserId],["sessions"],{push:false});
    return Response.json({ok:true,id});
  }
  const patch = req.method === "PATCH" && !!action;
  if (!patch && (action || req.method !== "POST")) return error("Unknown endpoint",404);
  if (!manager && (patch || !(await settings(scope)).membersCanCreateProjects)) return error("Manager access required",403);
  const projects = await list(scope);
  const original = patch ? projects.find(p => p.id === action) : undefined;
  const { name = original?.name, color, archived, activate = true, changeId = crypto.randomUUID(), atMs = now, sentAtMs, afterId } = b;
  if (!validId(name) || (color !== undefined && (typeof color !== "string" || !/^#[0-9a-f]{6}$/i.test(color))) ||
    (archived !== undefined && typeof archived !== "boolean") || typeof activate !== "boolean" || !validId(changeId) || !timestamp(atMs) ||
    (sentAtMs !== undefined && !timestamp(sentAtMs)) || (afterId != null && !validId(afterId))) return error("Invalid project");
  const match = projects.find(p => p.name.toLowerCase() === name.trim().toLowerCase());
  if (match && (patch ? match.id !== action : match.archivedAt === null)) return error("Project name already exists",409);
  const existing = original ?? match;
  const id = existing?.id ?? crypto.randomUUID();
  const project = { id, name:name.trim(), color:color ?? existing?.color ?? "#f2a950",
    archivedAt:patch ? (archived === undefined ? original!.archivedAt : archived ? now : null) : null };
  const writes = [existing
    ? db.prepare("UPDATE projects SET name=?,color=?,archived_at=? WHERE id=?").bind(project.name,project.color,project.archivedAt,id)
    : db.prepare("INSERT INTO projects(id,owner_user_id,organization_id,name,color,created_by,created_at) VALUES(?,?,?,?,?,?,?)")
      .bind(id,scope ? null : userId,scope || null,project.name,project.color,userId,now)];
  if (!patch && !scope) writes.push(toggle(true));
  if (!patch && activate) writes.push(change(changeId,scope,id,atMs,b.atMs === undefined ? undefined : sentAtMs,afterId ?? undefined));
  const cleared = patch && archived && await current(scope) === id;
  if (cleared) writes.push(change(crypto.randomUUID(),scope,null,now));
  await db.batch(writes);
  announce(affected(scope),["projects"],{urgent:patch ? archived !== undefined : activate,wake:cleared || (!patch && activate) ? userId : undefined});
  return Response.json({ project, reopened:!patch && !!match, activeProjectId:await current(scope) });
}
