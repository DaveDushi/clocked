import { changesFor, scopedRows, workScope } from "./team-scope.js";
import { unionMinutes } from "./session-intervals.js";
import { localDayStartUtc } from "./time.js";
import type { Env } from "./types";
import { silent, type Announce } from "./live.js";
import { isManagerRole } from "./memberships.js";
import { partition, type Override, type Switch } from "./project-time.js";

type ProjectRow = { id:string; name:string; color:string; archived_at:number|null };

export async function workState(env: Env, userId: string) {
  const [{results:teams},changes] = await Promise.all([
    env.DB.prepare(
      "SELECT m.organizationId AS id,o.name,m.role FROM work_member m JOIN organization o ON o.id=m.organizationId WHERE m.userId=? ORDER BY o.name"
    ).bind(userId).all<{id:string; name:string; role:string}>(),
    changesFor(env,userId),
  ]);
  return {teams, active:changes.at(-1)?.org ?? "", changes};
}

function error(message: string, status = 400) {
  return Response.json({error:message},{status});
}

export async function handleWork(req: Request, env: Env, userId: string, desktop = false, announce: Announce = silent) {
  const changed = () => announce([userId],["projects","sessions","policy"],{urgent:true});
  const {teams,active,changes} = await workState(env,userId);
  if (req.method === "GET") return Response.json({teams,active});
  if (req.method !== "POST" || !req.headers.get("content-type")?.includes("application/json")) return error("Expected JSON");
  const body = await req.json<Record<string,unknown>>().catch(() => null);
  if (!body || typeof body.to !== "string" || (body.to && !teams.some(t => t.id === body.to))) return error("Choose one of your teams.",403);
  const now = Date.now();
  if (body.leave !== undefined && typeof body.leave !== "boolean") return error("Invalid membership choice.");
  const to = body.to || null;
  const save = env.DB.prepare("INSERT OR REPLACE INTO work_change(user_id,at_ms,org) VALUES(?,?,?)");
  if (body.action === "switch") {
    if (body.expected !== undefined && body.expected !== active) {
      return error("The active team changed on another device. Refresh and try again.",409);
    }
    if (body.to !== active) {
      await save.bind(userId,now,to).run();
      changed();
    }
    return Response.json({active:body.to});
  }
  if (desktop || !["preview","apply"].includes(String(body.action))) return error("Unknown action");
  const source = teams.find(t => t.id === body.from);
  if (typeof body.from !== "string" || (body.from && !source) || body.from === body.to) return error("Choose different teams.");
  if (body.leave && (!source || source.role.split(",").includes("owner"))) return error("Transfer ownership before leaving.",403);
  if (typeof body.date !== "string" || !/^\d{4}-\d\d-\d\d$/.test(body.date) || typeof body.zone !== "string") return error("Choose a date and time zone.");
  const [y,m,d] = body.date.split("-").map(Number);
  if (y < 2000 || new Date(Date.UTC(y,m-1,d)).toISOString().slice(0,10) !== body.date) return error("Invalid date.");
  let at: number;
  try { at = localDayStartUtc(body.date,body.zone).getTime(); }
  catch { return error("Invalid time zone."); }
  if (at > now) return error("Choose today or an earlier date.");
  const from = body.from || null;
  const rows = (await env.DB.prepare(
    "SELECT start_utc,end_utc FROM sessions WHERE user_id=? AND end_utc > ? AND end_utc IS NOT NULL"
  ).bind(userId,new Date(at).toISOString()).all<{start_utc:string;end_utc:string}>()).results;
  const spans = scopedRows(rows,workScope(changes,from)).map(row => ({
    start:Math.max(at,Date.parse(row.start_utc)),end:Date.parse(row.end_utc)
  }));
  const minutes = unionMinutes(spans);
  // What moves: every stretch the source owned from that day on, whether or not
  // its sessions have arrived yet, and the tail of a session it kept past the
  // first enrollment.
  const owned = [{at_ms:0,org:null},...changes].flatMap((w,i,all) => w.org === from
    ? [{start:Math.max(at,w.at_ms),end:Math.min(now,all[i+1]?.at_ms ?? now)}] : []);
  const stretches: {start:number;end:number}[] = [];
  for (const w of [...owned,...spans].filter(w => w.end > w.start).sort((a,b) => a.start-b.start)) {
    const prior = stretches.at(-1);
    if (prior && w.start <= prior.end) prior.end = Math.max(prior.end,w.end);
    else stretches.push({...w});
  }
  // Projects move with the hours. Each one picked in that time is matched by
  // name in the destination, or added there when this account may add projects.
  const scoped = (sql:string, org:string|null) => env.DB.prepare(sql).bind(org ? null : userId,org);
  const projectsIn = async (org:string|null) => (await scoped(
    "SELECT id,name,color,archived_at FROM projects WHERE owner_user_id IS ? AND organization_id IS ?",org).all<ProjectRow>()).results;
  const theirs = new Map((await projectsIn(from)).map(p => [p.id,p]));
  const mine = (table:string) => env.DB.prepare(`SELECT * FROM ${table} WHERE user_id=? AND organization_id IS ?`).bind(userId,from);
  const switches = theirs.size ? (await mine("project_change").all<Switch>()).results : [];
  const overrides = theirs.size ? (await mine("project_override").all<Override>()).results : [];
  const labelled = (start:number, end:number) => partition([{date:"",start,end,startTimezone:"",endTimezone:""}],switches,overrides);
  const pieces = theirs.size ? stretches.flatMap(w => labelled(w.start,w.end)) : stretches.map(w => ({...w,projectId:null}));
  const used = new Set(pieces.map(p => p.projectId).filter(id => id !== null && theirs.has(id)));
  const key = (name:string) => name.trim().toLowerCase();
  const existing = new Map((used.size ? await projectsIn(to) : []).map(p => [key(p.name),p]));
  const target = teams.find(t => t.id === to);
  const mayAdd = !target || isManagerRole(target.role) || (await env.DB.prepare(
    "SELECT members_can_create_projects AS allowed FROM org_settings WHERE organizationId=?").bind(to).first<{allowed:number}>())?.allowed !== 0;
  const moved = new Map<string,ProjectRow>(), added: ProjectRow[] = [], left: string[] = [];
  for (const id of [...used].sort()) {
    const project = theirs.get(id!)!;
    const match = existing.get(key(project.name));
    if (match) moved.set(project.id,match);
    else if (mayAdd) {
      const copy = {...project,id:crypto.randomUUID()};
      added.push(copy);
      existing.set(key(copy.name),copy);
      moved.set(project.id,copy);
    } else left.push(project.name);
  }
  const names = (list:string[]) => list.sort((a,b) => a.localeCompare(b)).join(", ");
  const note = [
    moved.size ? "Projects move with the hours: " + names([...new Set([...moved.values()].map(p => p.name))]) + "." : "",
    left.length ? "Only managers can add projects to " + target!.name + ", so time on " + names(left) + " arrives as No project." : "",
  ].filter(Boolean).join(" ");
  const revision = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",new TextEncoder().encode(
    JSON.stringify([changes,from,to,at,!!body.leave,minutes,[...moved].map(([id,p]) => [id,added.includes(p) ? null : p.id]),left])
  )))).join("-");
  if (body.action === "preview") return Response.json({minutes,revision,note,active:active === body.from ? body.to : active});
  if (revision !== body.revision) return error("Hours or selection changed. Review the move again.",409);

  // Only replace intervals owned by the source. Preserve intervening work for other clients.
  const writes = [];
  if ((changes.filter(c => c.at_ms <= at).at(-1)?.org ?? null) === from) writes.push(save.bind(userId,at,to));
  writes.push(env.DB.prepare("UPDATE work_change SET org=? WHERE user_id=? AND at_ms>? AND org IS ?")
    .bind(to,userId,at,from));
  for (const p of added) writes.push(env.DB.prepare(
    "INSERT INTO projects(id,owner_user_id,organization_id,name,color,archived_at,created_by,created_at) VALUES(?,?,?,?,?,?,?,?)")
    .bind(p.id,to ? null : userId,to,p.name.trim(),p.color,p.archived_at,userId,now));
  if (added.length && !to) writes.push(env.DB.prepare(
    "INSERT INTO user_settings(userId,projects_enabled) VALUES(?,1) ON CONFLICT(userId) DO UPDATE SET projects_enabled=1").bind(userId));
  // Cover only what was transferred, with what each stretch was labelled
  // before. Destination switches before and after the move still apply to the
  // time that was already in that scope.
  const labels = pieces.map(p => ({id:crypto.randomUUID(),start:p.start,end:p.end,
    project:(p.projectId && moved.get(p.projectId)?.id) ?? null}));
  if (labels.length) writes.push(env.DB.prepare(`INSERT INTO project_override(id,user_id,organization_id,start_ms,end_ms,project_id,created_by,created_at)
    SELECT value->>'id',?1,?2,value->>'start',value->>'end',value->>'project',?1,?3 FROM json_each(?4)`)
    .bind(userId,to,now,JSON.stringify(labels)));
  // New time keeps going to the project that was active, or to none when that
  // one stayed behind.
  const last = [...switches].sort((a,b) => (a.order_ms ?? a.at_ms)-(b.order_ms ?? b.at_ms) || a.created_at-b.created_at || (a.id < b.id ? -1 : 1)).at(-1);
  const current = last?.project_id && !theirs.get(last.project_id)?.archived_at ? moved.get(last.project_id) : undefined;
  if (active === body.from && last) writes.push(env.DB.prepare(
    "INSERT INTO project_change(id,user_id,organization_id,at_ms,order_ms,project_id,created_at) VALUES(?,?,?,?,?,?,?)")
    .bind(crypto.randomUUID(),userId,to,now,now,current && !current.archived_at ? current.id : null,now));
  if (body.leave && source) {
    writes.push(env.DB.prepare("DELETE FROM member WHERE userId=? AND organizationId=? AND instr(role,'owner')=0")
      .bind(userId,source.id));
    writes.push(env.DB.prepare("UPDATE former_worker SET left_ms=? WHERE user_id=? AND org=?").bind(at,userId,source.id));
  }
  await env.DB.batch(writes);
  changed();
  if (added.length && to) announce({team:to},["projects"]);
  return Response.json({ok:true,minutes});
}
