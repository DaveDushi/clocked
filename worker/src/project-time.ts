import { formatHM, localDateString } from "./time.js";
import type { Env } from "./types";
import { changesFor, scopedRows, workScope } from "./team-scope.js";

type Label = { id:string; project_id:string|null; created_at:number };
export type Switch = Label & { at_ms:number; order_ms?:number|null };
export type Override = Label & { start_ms:number; end_ms:number };
export type Metadata = { name:string; color:string };
export type Worked = { date:string; start:number; end:number; startTimezone:string; endTimezone:string; scope?:string };
type Piece = Worked & { projectId:string|null };
const order = (c:Switch) => c.order_ms ?? c.at_ms;
const latest = (a:Label,b:Label) => a.created_at-b.created_at || (a.id < b.id ? -1 : a.id === b.id ? 0 : 1);

export function partition(work: Worked[], changes: Switch[], overrides: Override[]) {
  const events = [...changes].sort((a,b) => a.at_ms-b.at_ms || order(a)-order(b) || latest(a,b));
  const ordered = [...overrides].sort(latest).reverse();
  events.reverse();
  const cuts = [...new Set([...events.map(c => c.at_ms), ...ordered.flatMap(o => [o.start_ms,o.end_ms])])].sort((a,b) => a-b);
  const pieces: Piece[] = [];
  for (const interval of work) {
    let start = interval.start;
    const first = pieces.length;
    for (const end of [...cuts.filter(t => t > start && t < interval.end),interval.end]) {
      const override = ordered.find(o => o.start_ms <= start && start < o.end_ms);
      const projectId = (override ?? events.find(c => c.at_ms <= start))?.project_id ?? null;
      const prev = pieces.at(-1);
      if (pieces.length > first && prev?.projectId === projectId) {
        prev.end = end;
        prev.endTimezone = end === interval.end ? interval.endTimezone : interval.startTimezone;
      } else pieces.push({...interval,start,end,projectId,endTimezone:end === interval.end ? interval.endTimezone : interval.startTimezone});
      start = end;
    }
  }
  return pieces;
}

// The ledger already rounds each day. Apportion its integer target by exact
// duration, then apportion each project's share to its individual spans.
function allocate(weights:number[], target:number) {
  const total = weights.reduce((a,b) => a+b,0);
  const shares = weights.map(w => w * target / total);
  const minutes = shares.map(Math.floor);
  const left = target - minutes.reduce((a,b) => a+b,0);
  const order = shares.map((x,i) => ({ i, fraction:x-minutes[i] })).sort((a,b) => b.fraction-a.fraction);
  for (const {i} of order.slice(0,left)) minutes[i]++;
  return minutes;
}

function summarize(pieces:Piece[], metadata:Map<string,Metadata>, recordedMinutes:number) {
  // All hours covers every workspace, and two of them may each have a project
  // with the same name. Those share one row; their spans keep their own ids.
  const groups = new Map<string|null,Piece[]>();
  for (const p of pieces.sort((a,b) => a.start-b.start)) {
    if (!p.projectId || !metadata.has(p.projectId)) p.projectId = null;
    const key = p.projectId && metadata.get(p.projectId)!.name.trim().toLowerCase();
    if (!groups.has(key)) groups.set(key,[]);
    groups.get(key)!.push(p);
  }
  const duration = (p:Piece) => p.end-p.start;
  const totals = allocate([...groups.values()].map(g => g.reduce((s,p) => s+duration(p),0)),recordedMinutes);
  const minutes = new Map<Piece,number>();
  const label = (id:string|null) => id ? metadata.get(id)! : { name:"No project",color:"#89939e" };
  const projects = [...groups.values()].map((group,i) => {
    allocate(group.map(duration),totals[i]).forEach((n,j) => minutes.set(group[j],n));
    const id = group[0].projectId;
    const {name,color} = label(id);
    return {id,name,color,minutes:totals[i]};
  }).sort((a,b) => b.minutes-a.minutes);
  const wallMinute = (value:string) => Number(value.slice(0,2))*60 + Number(value.slice(3,5));
  const projectSpans = pieces.map(p => {
    const start = formatHM(new Date(p.start),p.startTimezone), end = formatHM(new Date(p.end),p.endTimezone);
    const {name,color} = label(p.projectId);
    // Where a clock change skips midnight, the day ends at what reads as 01:00.
    const endMin = localDateString(new Date(p.end),p.endTimezone) !== p.date ? 1440 : wallMinute(end)||1440;
    return { date:p.date, startMs:p.start,endMs:p.end,start,end,startMin:wallMinute(start),endMin,
      minutes:minutes.get(p)!,projectId:p.projectId,projectName:name,color,scope:p.scope ?? "", timezone:p.startTimezone };
  });
  return {projects,projectSpans};
}

export function resolveProjectTime(work:Worked[], changes:Switch[], overrides:Override[], metadata:Map<string,Metadata>, recordedMinutes:number) {
  return summarize(partition(work,changes,overrides),metadata,recordedMinutes);
}

export async function loadProjectTime(env:Env,user:string,org:string|undefined,all:boolean,work:Worked[],minutes:number, rows:{start_utc:string;end_utc:string}[] = []) {
  const db = env.DB;
  const empty = {projects:[],projectSpans:[]};
  if (!work.length) return empty;
  const history = all ? await changesFor(env,user) : [];
  // First enrollment keeps an already-running session with its original
  // owner. In an all-hours view, prefer explicitly shared work on overlap.
  const enrollment = history.findIndex(c => c.initial);
  const carry = enrollment < 0 ? [] : scopedRows(rows,workScope(history,history[enrollment-1]?.org ?? null))
    .map(r => ({start:history[enrollment].at_ms,end:Date.parse(r.end_utc)}))
    .filter(w => w.end > w.start && w.end <= (history[enrollment+1]?.at_ms ?? Infinity));
  const carryEnd = Math.max(0,...carry.map(w => w.end));
  const shared = carry.length ? scopedRows(rows,workScope(history,history[enrollment].org))
    .map(r => ({start:Date.parse(r.start_utc),end:Date.parse(r.end_utc)})).filter(w => w.start < carryEnd) : [];
  const cuts = [...new Set([...history.map(h => h.at_ms),...carry.map(w => w.end),...shared.flatMap(w => [w.start,w.end])])].sort((a,b) => a-b);
  const newest = [...history].reverse();
  const grouped = new Map<string,Worked[]>();
  for (const w of work) {
    let start = w.start;
    let prior: Worked | undefined;
    for (const end of [...cuts.filter(t => t > w.start && t < w.end),w.end]) {
      const retained = carry.some(w => w.start <= start && start < w.end) && !shared.some(w => w.start <= start && start < w.end);
      const scope = org ?? (retained ? history[enrollment-1]?.org : newest.find(h => h.at_ms<=start)?.org) ?? "";
      if (!grouped.has(scope)) grouped.set(scope,[]);
      if (prior?.scope === scope) prior.end = end;
      else {
        prior = {...w,scope,start,end};
        grouped.get(scope)!.push(prior);
      }
      start = end;
    }
  }
  const metadata = new Map<string,Metadata>(), pieces:Piece[] = [];
  for (const [scope,intervals] of grouped) {
    const rows = (await db.prepare("SELECT id,name,color FROM projects WHERE owner_user_id IS ? AND organization_id IS ?")
      .bind(scope ? null : user,scope || null).all<Metadata & {id:string}>()).results;
    if (!rows.length) {
      pieces.push(...partition(intervals,[],[]));
      continue;
    }
    for (const row of rows) metadata.set(row.id,row);
    const from = Math.min(...intervals.map(w => w.start)), to = Math.max(...intervals.map(w => w.end));
    // Starts at the last switch before the interval, which decides the project it opens with.
    const changes = await db.prepare(`SELECT * FROM project_change WHERE user_id=?1 AND organization_id IS ?2 AND at_ms<?3 AND
      at_ms>=coalesce((SELECT max(at_ms) FROM project_change WHERE user_id=?1 AND organization_id IS ?2 AND at_ms<?4),?4)`)
      .bind(user,scope || null,to,from).all<Switch>();
    const overrides = await db.prepare("SELECT * FROM project_override WHERE user_id=? AND organization_id IS ? AND start_ms<? AND end_ms>?")
      .bind(user,scope || null,to,from).all<Override>();
    pieces.push(...partition(intervals,changes.results,overrides.results));
  }
  return metadata.size ? summarize(pieces,metadata,minutes) : empty;
}
