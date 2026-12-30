import { breakStats } from "./break-stats.js";
import { getEffectiveDelivery, getTeamDelivery } from "./delivery.js";
import { silent, type Announce } from "./live.js";
import { handleManualSession } from "./manual-session.js";
import { getPrimaryMembership, isManagerRole } from "./memberships.js";
import { rateLimitAllowDurable } from "./rate-limit.js";
import { buildTimesheet, vacationDates, weekStart } from "./report.js";
import { parsePeriodParam } from "./security.js";
import { readSent } from "./sent-log.js";
import { mergeTimeIntervals } from "./session-intervals.js";
import { workScope } from "./team-scope.js";
import { localDateString, previousMonthPeriod } from "./time.js";
import type { Env } from "./types";
import { payrollDocuments } from "./tzav8-documents.js";
import { workState } from "./work-teams.js";
import { canMutateSessions, getWorkerEditPermission } from "./worker-permissions.js";

interface Account { id: string; email: string }

const json = (body: unknown, status = 200) =>
  Response.json(body, { status, headers: { "cache-control": "no-store" } });

export function resolvePeriod(url: URL, timezone: string): string | null {
  const raw = url.searchParams.get("period");
  if (raw == null || raw === "") return previousMonthPeriod(new Date(), timezone);
  return parsePeriodParam(raw);
}

/** Report options for the account's own hours: all of them, or the `work` team ("" is personal). */
export async function ownReport(env: Env, user: Account, url: URL, loaded?: Awaited<ReturnType<typeof workState>>) {
  const selected = url.searchParams.get("work");
  const work = selected === null ? null : loaded ?? await workState(env, user.id);
  const organizationId = work?.teams.find((t) => t.id === selected)?.id;
  const { schedule } = organizationId ? await getTeamDelivery(env, organizationId)
    : await getEffectiveDelivery(env, { userId: user.id, email: user.email });
  const scope = work ? workScope(work.changes, selected || null) : { kind: "personal" as const };
  return { scope, organizationId, timezone: schedule.timezone };
}

async function ownHours(env: Env, user: Account, options: Awaited<ReturnType<typeof ownReport>>, period: string, now: Date, includeProjects = true) {
  const today = localDateString(now, options.timezone);
  const membership = options.organizationId ? undefined : await getPrimaryMembership(env, user.id);
  const teamId = options.organizationId ?? membership?.organizationId;
  const { report, projects, projectSpans, sessions, recordedDays, weekMinutes } = await buildTimesheet({
    env, period, userId: user.id, now, ...options, includeProjects, membership,
    weekOf: today.startsWith(period) ? weekStart(today) : undefined,
  });
  const [documents, own, team] = await Promise.all([
    payrollDocuments(env, user.id, report.tzav8 ?? [], options.organizationId, membership),
    readSent(env, { kind: "personal", id: user.id }, period),
    teamId ? readSent(env, { kind: "team", id: teamId }, period) : Promise.resolve<Record<string, string>>({}),
  ]);
  const sent = [own[user.id], team[user.id]].filter(Boolean).sort().at(-1) ?? null;
  return { ...report, documents, projects, projectSpans, sessions, recordedDays, stats: breakStats(recordedDays),
    today, sent, ...(weekMinutes === undefined ? {} : { weekMinutes }),
    vacation: recordedDays.length || report.tzav8 ? vacationDates(report.days) : [] };
}

/** GET /api/hours for the signed-in dashboard account. */
export async function handleHours(url: URL, env: Env, user: Account): Promise<Response> {
  const options = await ownReport(env, user, url);
  const period = resolvePeriod(url, options.timezone);
  if (!period) return json({ error: "invalid period" }, 400);
  return json(await ownHours(env, user, options, period, new Date()));
}

async function editTarget(env: Env, work: Awaited<ReturnType<typeof workState>>, url: URL) {
  const selected = url.searchParams.get("work") ?? work.active;
  const team = work.teams.find(t => t.id === selected);
  if (selected && !team) return null;
  const permission = team && !isManagerRole(team.role) ? await getWorkerEditPermission(env, team.id) : "full";
  return { selected, permission };
}

/** The dashboard and paired devices share the same scope, authorization and write budget. */
export async function handleOwnManualSession(req: Request, url: URL, env: Env, user: Account, announce: Announce = silent) {
  const work = await workState(env, user.id);
  const target = await editTarget(env, work, url);
  if (!target) return json({ error: "Select a current team." }, 403);
  if (req.method === "POST" || req.method === "PATCH" || req.method === "DELETE") {
    if (!canMutateSessions(target.permission, req.method)) {
      return json({ error: "your team manager controls timesheet adjustments" }, 403);
    }
    if (!(await rateLimitAllowDurable(env.DB, `manual-session:${user.id}`, 60, 60 * 60_000))) {
      return json({ error: "too many requests" }, 429);
    }
  }
  const { schedule } = target.selected ? await getTeamDelivery(env, target.selected)
    : await getEffectiveDelivery(env, { userId: user.id, email: user.email });
  return handleManualSession(req, url, env, user.id, user.id, schedule.timezone, workScope(work.changes, target.selected || null), announce);
}

/** The same limit as MOBILE_SESSION_CAP_MS. Importing it would be circular. */
const PHONE_LIMIT_MS = 8 * 60 * 60 * 1000;
const CLOSED_SINCE = "SELECT start_utc, end_utc FROM sessions WHERE user_id = ?1 AND end_utc IS NOT NULL AND end_utc > ?2";
/** Written as mobile_session_closed writes it, so a span keeps its start when the session closes. */
const utcText = (ms: string) => `strftime('%Y-%m-%dT%H:%M:%fZ', (${ms}) / 1000.0, 'unixepoch')`;
const WITH_RUNNING_PHONE = `${CLOSED_SINCE}
  UNION ALL SELECT ${utcText("start_ms")}, ${utcText(`min(COALESCE(paused_ms, ?3), COALESCE(shift_start_ms, start_ms) + ${PHONE_LIMIT_MS})`)}
    FROM mobile_session WHERE user_id = ?1 AND end_ms IS NULL`;

/**
 * The account's worked time on every device from `since`, a device's local midnight
 * in milliseconds, merged so each moment counts once. Null for an instant that cannot
 * be today's midnight. `runningPhone` adds the open phone session up to its pause, its
 * limit or `now`. The timesheet counts that session only once it has closed.
 */
export function workedSinceQuery(
  env: Env, userId: string, since: number, now: number, { runningPhone = false } = {},
): D1PreparedStatement | null {
  // A local day is at most 25 hours long.
  if (!(since <= now && now - since <= 26 * 3_600_000)) return null;
  const from = new Date(since).toISOString();
  return runningPhone ? env.DB.prepare(WITH_RUNNING_PHONE).bind(userId, from, now) : env.DB.prepare(CLOSED_SINCE).bind(userId, from);
}

/** The rows of `workedSinceQuery`, merged and cut at `since`. */
export function workedSpans(rows: readonly { start_utc: string; end_utc: string }[], since: number): [number, number][] {
  return mergeTimeIntervals(rows.map((row) => ({
    start: Math.max(Date.parse(row.start_utc), since), end: Date.parse(row.end_utc),
  }))).map(({ start, end }) => [start, end]);
}

export async function workedSince(
  env: Env, userId: string, since: number, now: number, options: { runningPhone?: boolean } = {},
): Promise<[number, number][] | null> {
  const query = workedSinceQuery(env, userId, since, now, options);
  return query && workedSpans((await query.all<{ start_utc: string; end_utc: string }>()).results ?? [], since);
}

/**
 * The same day total for the reply to POST /sessions?since=<instant>. Empty when it
 * cannot be given: the upload is already stored, and the computer can still ask
 * /desktop/today.
 */
export async function uploadedToday(url: URL, env: Env, userId: string, now = Date.now()): Promise<{ today?: [number, number][] }> {
  const since = url.searchParams.get("since");
  if (!since) return {};
  try {
    const today = await workedSince(env, userId, Date.parse(since), now, { runningPhone: true });
    return today ? { today } : {};
  } catch (e) {
    console.error("day total after upload failed:", String((e as Error)?.message ?? e));
    return {};
  }
}

/** GET /desktop/today?since=<instant> for a computer's day total. */
export async function handleDesktopToday(url: URL, env: Env, userId: string, now = Date.now()): Promise<Response> {
  const spans = await workedSince(env, userId, Date.parse(url.searchParams.get("since") ?? ""), now, { runningPhone: true });
  return spans ? json({ spans }) : json({ error: "invalid since" }, 400);
}

/**
 * GET /mobile/hours for an authenticated, approved account: the dashboard's own-hours
 * data including projects, plus the teams it can be filtered by. Defaults to the current month.
 */
export async function handleMobileHours(url: URL, env: Env, userId: string, now = new Date()): Promise<Response> {
  const [row, work] = await Promise.all([
    env.DB.prepare("SELECT email FROM user WHERE id = ?").bind(userId).first<{ email: string }>(),
    workState(env, userId),
  ]);
  if (!row) return json({ error: "unauthorized" }, 401);
  const user = { id: userId, email: row.email };
  const options = await ownReport(env, user, url, work);
  const raw = url.searchParams.get("period");
  const period = raw ? parsePeriodParam(raw) : localDateString(now, options.timezone).slice(0, 7);
  if (!period) return json({ error: "invalid period" }, 400);
  const { teams, active, changes } = work;
  // Same rule as the dashboard: one team and nothing unusual needs no filter.
  const filter = teams.length > 1 || (teams.length === 1 && (!active || changes.length > 1));
  const target = await editTarget(env, work, url);
  if (!target) return json({ error: "Select a current team." }, 403);
  const hours = await ownHours(env, user, options, period, now);
  const combined = filter && !url.searchParams.has("work");
  return json({ ...hours, editWork: combined ? null : target.selected,
    editPermission: combined ? "none" : target.permission,
    teams: filter ? teams.map(({ id, name }) => ({ id, name })) : [] });
}
