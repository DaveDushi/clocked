import { changesFor, scopedRows, workScope } from "./team-scope.js";
import { unionMinutes } from "./session-intervals.js";
import { wallToUtc } from "./time.js";
import type { Env } from "./types";
import { silent, type Announce } from "./live.js";

export async function workState(env: Env, userId: string) {
  const teams = (await env.DB.prepare(
    "SELECT m.organizationId AS id,o.name,m.role FROM work_member m JOIN organization o ON o.id=m.organizationId WHERE m.userId=? ORDER BY o.name"
  ).bind(userId).all<{id:string; name:string; role:string}>()).results;
  const changes = await changesFor(env,userId);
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
  try { at = wallToUtc(y,m,d,0,0,0,body.zone).getTime(); }
  catch { return error("Invalid time zone."); }
  if (at > now) return error("Choose today or an earlier date.");
  const from = body.from || null;
  const rows = (await env.DB.prepare(
    "SELECT start_utc,end_utc FROM sessions WHERE user_id=? AND end_utc > ? AND end_utc IS NOT NULL"
  ).bind(userId,new Date(at).toISOString()).all<{start_utc:string;end_utc:string}>()).results;
  const minutes = unionMinutes(scopedRows(rows,workScope(changes,from)).map(row => ({
    start:Math.max(at,Date.parse(row.start_utc)),end:Date.parse(row.end_utc)
  })));
  const revision = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",new TextEncoder().encode(
    JSON.stringify([changes,from,to,at,!!body.leave,minutes])
  )))).join("-");
  if (body.action === "preview") return Response.json({minutes,revision,note:"Moved hours arrive as No project.",active:active === body.from ? body.to : active});
  if (revision !== body.revision) return error("Hours or selection changed. Review the move again.",409);

  // Only replace intervals owned by the source. Preserve intervening work for other clients.
  const writes = [];
  if ((changes.filter(c => c.at_ms <= at).at(-1)?.org ?? null) === from) writes.push(save.bind(userId,at,to));
  writes.push(env.DB.prepare("UPDATE work_change SET org=? WHERE user_id=? AND at_ms>? AND org IS ?")
    .bind(to,userId,at,from));
  // Mask only the transferred windows. Destination switches before and after
  // the move still apply to the time that was already in that scope.
  const windows = [{at_ms:0,org:null},...changes];
  for (const [i,w] of windows.entries()) {
    const start = Math.max(at,w.at_ms), end = Math.min(now,windows[i+1]?.at_ms ?? now);
    if (w.org !== from || start >= end) continue;
    writes.push(env.DB.prepare("INSERT INTO project_override(id,user_id,organization_id,start_ms,end_ms,project_id,created_by,created_at) VALUES(?,?,?,?,?,NULL,?,?)")
      .bind(crypto.randomUUID(),userId,to,start,end,userId,now));
  }
  if (body.leave && source) {
    writes.push(env.DB.prepare("DELETE FROM member WHERE userId=? AND organizationId=? AND instr(role,'owner')=0")
      .bind(userId,source.id));
    writes.push(env.DB.prepare("UPDATE former_worker SET left_ms=? WHERE user_id=? AND org=?").bind(at,userId,source.id));
  }
  await env.DB.batch(writes);
  changed();
  return Response.json({ok:true,minutes});
}
