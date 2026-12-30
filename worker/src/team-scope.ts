import { orgPlan } from "./plans.js";
import { getPrimaryMembership } from "./memberships.js";
import type { Env } from "./types";

export type SessionScope = { kind: "personal" } | { kind: "team"; organizationId?: string | null; since: string; windows?: WorkWindow[] };

export type Change = { at_ms: number; org: string | null; initial: number };
type WorkWindow = { from: number; to: number; initial: boolean; carryUntil?: number };

export async function changesFor(env: Env, userId: string) {
  return (await env.DB.prepare("SELECT at_ms,org,initial FROM work_change WHERE user_id=? ORDER BY at_ms")
    .bind(userId).all<Change>()).results;
}

export function workScope(changes: Change[], org: string | null): SessionScope {
  const windows: WorkWindow[] = [];
  if (!org) windows.push({from: 0, to: changes[0]?.at_ms ?? Infinity, initial: false});
  changes.forEach((change, i) => {
    if (change.org !== org) return;
    const previous = windows.at(-1);
    const to = changes[i+1]?.at_ms ?? Infinity;
    if (previous && previous.to === change.at_ms) previous.to = to;
    else windows.push({from:change.at_ms, to, initial:!!change.initial});
  });
  // First enrollment never shares a recording already in progress. Keep that
  // recording with its previous owner until the next explicit switch.
  const initial = changes.findIndex(c => c.initial === 1);
  if (initial >= 0) {
    const prior = windows.find(w => w.to === changes[initial].at_ms);
    if (prior) prior.carryUntil = changes[initial + 1]?.at_ms ?? Infinity;
  }
  const since = new Date(windows[0]?.from ?? 253402300799999).toISOString();
  if (windows.length === 1 && windows[0].initial && windows[0].to === Infinity) return {kind:"team", organizationId:org, since};
  return {kind:"team", organizationId:org, since, windows};
}

export function sessionInScope(start: string, scope: SessionScope, end = start): boolean {
  if (scope.kind === "personal") return true;
  const a = Date.parse(start), b = Date.parse(end);
  return scope.windows ? scope.windows.some(w => a >= w.from && a < w.to && b <= w.to)
    : a >= Date.parse(scope.since);
}

export function scopedRows<T extends {start_utc:string; end_utc:string}>(rows: T[], scope: SessionScope): T[] {
  if (scope.kind === "personal") return rows;
  const windows = scope.windows;
  if (!windows) return rows.filter(row => sessionInScope(row.start_utc, scope));
  return rows.flatMap(row => {
    const a = Date.parse(row.start_utc), b = Date.parse(row.end_utc);
    return windows.flatMap(w => {
      if (b <= w.from || a >= w.to || (w.initial && a < w.from)) return [];
      return [{...row, start_utc: new Date(Math.max(a,w.from)).toISOString(), end_utc: new Date(Math.min(b,w.carryUntil ?? w.to)).toISOString()}];
    });
  });
}

type ScopeMember = { role: string; metadata: string | null };

function personalOwner(member: ScopeMember) {
  return member.metadata && orgPlan(member.metadata) === "single" && member.role.split(",").includes("owner");
}

export function teamScope(member: ScopeMember, changes: Change[], organizationId: string): SessionScope {
  return personalOwner(member) ? { kind: "personal" } : workScope(changes, organizationId);
}

/** A current member with no switches has an empty history. A former member has no entry. */
export async function teamHistories(env: Env, organizationId: string, userIds: readonly string[]) {
  const histories = new Map<string, Change[]>();
  if (!userIds.length) return histories;
  const rows = await env.DB.prepare(
    `SELECT m.userId, c.at_ms, c.org, c.initial
       FROM (SELECT DISTINCT userId FROM member
              WHERE organizationId = ? AND userId IN (SELECT value FROM json_each(?))) m
       LEFT JOIN work_change c ON c.user_id = m.userId
      ORDER BY c.at_ms`,
  ).bind(organizationId, JSON.stringify(userIds)).all<
    { userId: string } & (Change | { at_ms: null; org: null; initial: null })
  >();
  for (const row of rows.results) {
    const history = histories.get(row.userId) ?? [];
    if (row.at_ms !== null) history.push(row);
    histories.set(row.userId, history);
  }
  return histories;
}

export async function getTeamSessionScope(env: Env, userId: string, organizationId: string): Promise<SessionScope | null> {
  const member = await env.DB.prepare(`SELECT m.role, o.metadata
    FROM member m JOIN organization o ON o.id = m.organizationId
    WHERE m.userId = ? AND m.organizationId = ?`)
    .bind(userId, organizationId).first<ScopeMember>();
  if (!member) return null;
  const changes = personalOwner(member) ? [] : await changesFor(env, userId);
  return teamScope(member, changes, organizationId);
}

export async function getEffectiveSessionScope(env: Env, userId: string): Promise<SessionScope> {
  const member = await getPrimaryMembership(env, userId);
  if (!member) return {kind:"personal"};
  return await getTeamSessionScope(env,userId,member.organizationId) ?? workScope([],member.organizationId);
}
