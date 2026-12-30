import { dutyEnabled } from "./worker-permissions.js";
import { getPrimaryMembership, type PrimaryMembership } from "./memberships.js";
import { ownDocuments } from "./tzav8-documents.js";
import type { Env } from "./types";
import { silent, type Announce } from "./live.js";
import { effectiveWorkingHours } from "./working-hours.js";

export type DutyRange = { start: string; end: string; weekdays: string };

export function dutyDates(days: { date: string }[], ranges: DutyRange[]): string[] {
  return days.map(day => day.date).filter(date => {
    const weekday = String(new Date(date + "T00:00:00Z").getUTCDay() || 7);
    return ranges.some(range => range.start <= date && date <= range.end && range.weekdays.includes(weekday));
  });
}

function validDate(value: unknown): value is string {
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(value)) return false;
  const date = new Date(value + "T00:00:00Z");
  return Number.isFinite(date.getTime()) && date.toISOString().startsWith(value);
}

/** `primary` follows the same rule as in dutyEnabled. */
export async function listDuty(env: Env, userId: string, organizationId?: string, primary?: PrimaryMembership | null) {
  const membership = organizationId ? await env.DB.prepare("SELECT id FROM member WHERE userId = ? AND organizationId = ?").bind(userId, organizationId).first<{ id: string }>()
    : primary === undefined ? await getPrimaryMembership(env, userId) : primary;
  if (organizationId && !membership) return [];
  return (await env.DB.prepare("SELECT start, end, weekdays FROM tzav8 WHERE user_id = ? AND membership_id IS ? ORDER BY start DESC, end DESC")
    .bind(userId, membership?.id ?? null).all<DutyRange>()).results;
}

export async function dutyDetails(env: Env, userId: string) {
  const documents = await ownDocuments(env, userId);
  return (await listDuty(env, userId)).map(range => ({
    ...range, documents: documents.filter(d => d.start === range.start && d.end === range.end),
  }));
}

async function dutyWeekdays(env: Env, userId: string) {
  const { schedule } = await effectiveWorkingHours(env, userId);
  return schedule?.mode === "scheduled" ? schedule.days.join("") : "12345";
}

export async function handleDuty(req: Request, env: Env, userId: string, announce: Announce = silent) {
  if (!await dutyEnabled(env, userId)) return Response.json({ error: "Tzav 8 is disabled." }, { status: 403 });
  if (req.method === "GET") {
    const ranges = await dutyDetails(env, userId);
    const data = new URL(req.url).searchParams.has("editor") ? { ranges, weekdays: await dutyWeekdays(env, userId) } : ranges;
    return Response.json(data, { headers: { "Cache-Control": "no-store" } });
  }
  if (req.method !== "POST" && req.method !== "DELETE") return new Response(null, { status: 405 });
  const body = await req.json<{ start?: unknown; end?: unknown }>().catch(() => null);
  const start = body?.start, end = body?.end;
  if (!validDate(start) || !validDate(end) || end < start) {
    return Response.json({ error: "Choose valid dates with the end on or after the start." }, { status: 400 });
  }
  let result: D1Result;
  const membershipId = (await getPrimaryMembership(env, userId))?.id ?? null;
  if (req.method === "DELETE") {
    result = await env.DB.prepare("DELETE FROM tzav8 WHERE user_id = ? AND start = ? AND end = ? AND membership_id IS ?").bind(userId, start, end, membershipId).run();
  } else {
    // Preserve the workweek even if the employee's schedule changes later.
    const weekdays = await dutyWeekdays(env, userId);
    result = await env.DB.prepare("INSERT INTO tzav8 (user_id, start, end, weekdays, membership_id) VALUES (?, ?, ?, ?, ?) ON CONFLICT DO NOTHING")
      .bind(userId, start, end, weekdays, membershipId).run();
  }
  if (result.meta.changes) announce([userId], ["sessions"], { push: false });
  return Response.json(await dutyDetails(env, userId));
}
