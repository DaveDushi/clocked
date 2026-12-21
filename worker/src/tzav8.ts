import type { Env } from "./types";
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

export async function listDuty(env: Env, userId: string) {
  return (await env.DB.prepare("SELECT start, end, weekdays FROM tzav8 WHERE user_id = ? ORDER BY start DESC, end DESC")
    .bind(userId).all<DutyRange>()).results;
}

export async function handleDuty(req: Request, env: Env, userId: string) {
  if (req.method === "GET") return Response.json(await listDuty(env, userId));
  if (req.method !== "POST" && req.method !== "DELETE") return new Response(null, { status: 405 });
  const body = await req.json<{ start?: unknown; end?: unknown }>().catch(() => null);
  const start = body?.start, end = body?.end;
  if (!validDate(start) || !validDate(end) || end < start) {
    return Response.json({ error: "Choose valid dates with the end on or after the start." }, { status: 400 });
  }
  if (req.method === "DELETE") {
    await env.DB.prepare("DELETE FROM tzav8 WHERE user_id = ? AND start = ? AND end = ?").bind(userId, start, end).run();
  } else {
    // Preserve the workweek even if the employee's schedule changes later.
    const { schedule } = await effectiveWorkingHours(env, userId);
    const weekdays = schedule?.mode === "scheduled" ? schedule.days.join("") : "12345";
    await env.DB.prepare("INSERT INTO tzav8 (user_id, start, end, weekdays) VALUES (?, ?, ?, ?) ON CONFLICT DO NOTHING")
      .bind(userId, start, end, weekdays).run();
  }
  return Response.json(await listDuty(env, userId));
}
