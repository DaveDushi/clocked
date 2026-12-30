import type { Env } from "./types";
import { silent, type Announce } from "./live.js";
import { orgPlan } from "./plans.js";
import { orgIdForUser } from "./settings.js";
import { PRIMARY_MEMBERSHIP_ORDER_SQL } from "./memberships.js";
import {
  DEFAULT_SEND_TIME,
  DEFAULT_SEND_TIMEZONE,
  isValidSendDay,
  isValidSendTime,
  isValidTimeZone,
  type SendSchedule,
} from "./schedule.js";

type DeliveryTarget =
  | { kind: "personal"; userId: string; email: string }
  | { kind: "team"; organizationId: string };

export type TeamReportFormat = "per-member" | "workbook";

export async function getTeamReportFormat(env: Env, organizationId: string): Promise<TeamReportFormat> {
  const row = await env.DB.prepare("SELECT report_format FROM org_settings WHERE organizationId = ?")
    .bind(organizationId).first<{ report_format: string }>();
  return row?.report_format === "workbook" ? "workbook" : "per-member";
}

interface StoredDelivery {
  send_frequency: SendSchedule['frequency'] | null;
  send_start_date: string | null;
  mail_to: string | null;
  send_day: number | null;
  send_time: string | null;
  send_timezone: string | null;
}

interface Delivery {
  recipients: string[];
  schedule: SendSchedule;
}

interface EffectiveDelivery extends Delivery {
  managed: boolean;
}

interface AccountDelivery extends EffectiveDelivery {
  id: string;
  email: string;
  teamOrganizationId: string | null;
}

function normalizeSchedule(row: Omit<StoredDelivery, "mail_to"> | null): SendSchedule {
  return {
    ...(row?.send_frequency && row.send_frequency !== "monthly" ? { frequency: row.send_frequency } : {}),
    ...(row?.send_start_date ? { startDate: row.send_start_date } : {}),
    day: isValidSendDay(row?.send_day) && (row?.send_frequency !== "weekly" || row.send_day <= 7) ? row.send_day : 1,
    time: isValidSendTime(row?.send_time) ? row.send_time : DEFAULT_SEND_TIME,
    timezone: isValidTimeZone(row?.send_timezone) ? row.send_timezone : DEFAULT_SEND_TIMEZONE,
  };
}

/** Include the default schedule for accounts and teams without a settings row. */
export async function listSchedules(env: Env): Promise<SendSchedule[]> {
  const rows = await env.DB.prepare(
    `SELECT send_day, send_time, send_timezone, send_frequency, send_start_date FROM org_settings
     UNION SELECT send_day, send_time, send_timezone, send_frequency, send_start_date FROM user_settings`,
  ).all<Omit<StoredDelivery, "mail_to">>();
  const schedules = new Map<string, SendSchedule>();
  for (const row of [...rows.results, null]) {
    const schedule = normalizeSchedule(row);
    schedules.set(JSON.stringify(schedule), schedule);
  }
  return [...schedules.values()];
}

function parseRecipients(raw: string | null): string[] {
  return [...new Set((raw ?? "").split(/[\n,]/).map((value) => value.trim()).filter(Boolean))];
}

/** Account settings use the primary membership. Cron sends separately for each team. */
async function readDeliveries(
  env: Env,
  user: { userId: string; email: string } | null,
): Promise<AccountDelivery[]> {
  const result = await env.DB.prepare(
    `WITH first_membership AS (
       SELECT m.userId, m.organizationId, o.metadata,
              ROW_NUMBER() OVER (PARTITION BY m.userId ORDER BY ${PRIMARY_MEMBERSHIP_ORDER_SQL}) AS position
         FROM member m JOIN organization o ON o.id = m.organizationId
         ${user ? "WHERE m.userId = ?" : ""}
     )
     SELECT u.id, COALESCE(?, u.email) AS email, fm.organizationId, fm.metadata,
            CASE WHEN fm.organizationId IS NOT NULL THEN os.mail_to ELSE us.mail_to END AS mail_to,
            CASE WHEN fm.organizationId IS NOT NULL THEN os.send_day ELSE us.send_day END AS send_day,
            CASE WHEN fm.organizationId IS NOT NULL THEN os.send_time ELSE us.send_time END AS send_time,
            CASE WHEN fm.organizationId IS NOT NULL THEN os.send_timezone ELSE us.send_timezone END AS send_timezone,
            CASE WHEN fm.organizationId IS NOT NULL THEN os.send_frequency ELSE us.send_frequency END AS send_frequency,
            CASE WHEN fm.organizationId IS NOT NULL THEN os.send_start_date ELSE us.send_start_date END AS send_start_date,
            manager_user.email AS manager_email
       FROM user u
       LEFT JOIN first_membership fm ON fm.userId = u.id AND ${user ? "fm.position = 1" : "(fm.position = 1 OR CASE WHEN json_valid(fm.metadata) THEN json_extract(fm.metadata, '$.plan') END IN ('team','teamplus','enterprise'))"}
       LEFT JOIN user_settings us ON us.userId = u.id
       LEFT JOIN org_settings os ON os.organizationId = fm.organizationId
       LEFT JOIN member manager ON manager.organizationId = fm.organizationId
         AND (manager.role LIKE '%owner%' OR manager.role LIKE '%admin%')
       LEFT JOIN user manager_user ON manager_user.id = manager.userId
       ${user ? "WHERE u.id = ?" : ""}
       ORDER BY fm.position, manager.createdAt`,
  ).bind(...(user ? [user.userId, user.email, user.userId] : [null])).all<StoredDelivery & {
    id: string;
    email: string;
    organizationId: string | null;
    metadata: string | null;
    manager_email: string | null;
  }>();

  const accounts = new Map<string, { delivery: AccountDelivery; managers: Set<string> }>();
  for (const row of result.results ?? []) {
    const key = JSON.stringify([row.id,row.organizationId]);
    let account = accounts.get(key);
    if (!account) {
      account = {
        delivery: {
          id: row.id,
          email: row.email,
          teamOrganizationId: orgPlan(row.metadata) !== "single" ? row.organizationId : null,
          recipients: parseRecipients(row.mail_to),
          schedule: normalizeSchedule(row),
          managed: row.organizationId !== null,
        },
        managers: new Set(),
      };
      accounts.set(key, account);
    }
    if (row.manager_email) account.managers.add(row.manager_email);
  }
  return [...accounts.values()].map(({ delivery, managers }) => ({
    ...delivery,
    recipients: delivery.recipients.length > 0 ? delivery.recipients
      : managers.size > 0 ? [...managers] : [delivery.email],
  }));
}

export async function getEffectiveDelivery(
  env: Env,
  user: { userId: string; email: string },
): Promise<EffectiveDelivery> {
  const [delivery] = await readDeliveries(env, user);
  return delivery
    ? { recipients: delivery.recipients, schedule: delivery.schedule, managed: delivery.managed }
    : { recipients: [user.email], schedule: normalizeSchedule(null), managed: false };
}

/** Bulk selection keeps the per-minute cron from resolving each account separately. */
export async function listDeliveries(env: Env): Promise<AccountDelivery[]> {
  return readDeliveries(env, null);
}

export async function getTeamDelivery(env: Env, organizationId: string): Promise<Delivery & {
  defaultRecipients: string[];
}> {
  const row = await env.DB.prepare(
    "SELECT mail_to, send_day, send_time, send_timezone, send_frequency, send_start_date FROM org_settings WHERE organizationId = ?",
  ).bind(organizationId).first<StoredDelivery>();
  const managers = await env.DB.prepare(
    `SELECT u.email FROM member m JOIN user u ON u.id = m.userId
      WHERE m.organizationId = ? AND (m.role LIKE '%owner%' OR m.role LIKE '%admin%')
      ORDER BY m.createdAt`,
  ).bind(organizationId).all<{ email: string }>();
  return {
    recipients: parseRecipients(row?.mail_to ?? null),
    schedule: normalizeSchedule(row),
    defaultRecipients: [...new Set((managers.results ?? []).map((manager) => manager.email).filter(Boolean))],
  };
}

function parseDelivery(input: unknown): Delivery | string {
  const body = input !== null && typeof input === "object" ? input : {};
  const rawRecipients = "recipients" in body ? body.recipients : undefined;
  const recipients = Array.isArray(rawRecipients)
    ? rawRecipients.map((value: unknown) => typeof value === "string" ? value.trim() : "").filter(Boolean)
    : [];
  if (recipients.length === 0) return "at least one recipient required";
  if (recipients.length > 20) return "too many recipients";
  if (!recipients.every((value) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value))) return "Enter a valid email address for every recipient.";

  const frequency = "sendFrequency" in body ? body.sendFrequency : "monthly";
  if (frequency !== "monthly" && frequency !== "weekly" && frequency !== "biweekly" && frequency !== "semimonthly") return "invalid send frequency";
  const rawDay = "sendDay" in body ? body.sendDay : undefined;
  const day = rawDay === undefined ? 1 : Number(rawDay);
  if (!isValidSendDay(day) || (frequency !== "monthly" && day > (frequency === "semimonthly" ? 1 : 7))) return "invalid send day";
  const startDate = frequency === "biweekly" && "sendStartDate" in body ? body.sendStartDate : undefined;
  if (frequency === "biweekly") {
    if (typeof startDate !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(startDate)) return "Choose a starting date.";
    const start = new Date(startDate + "T00:00:00Z");
    if (isNaN(start.getTime()) || start.toISOString().slice(0, 10) !== startDate ||
        (day && (start.getUTCDay() || 7) !== day)) return "Choose a starting date on the selected weekday.";
  }
  const rawTime = "sendTime" in body ? body.sendTime : undefined;
  const time = rawTime === undefined ? DEFAULT_SEND_TIME
    : typeof rawTime === "string" ? rawTime.trim() : rawTime;
  if (!isValidSendTime(time)) return "invalid send time";
  const rawTimezone = "sendTimezone" in body ? body.sendTimezone : undefined;
  const timezone = rawTimezone === undefined ? DEFAULT_SEND_TIMEZONE
    : typeof rawTimezone === "string" ? rawTimezone.trim() : rawTimezone;
  if (!isValidTimeZone(timezone)) return "Choose a timezone from the list, such as Europe/London.";
  return { recipients, schedule: { day, time, timezone, ...(frequency !== "monthly" ? { frequency } : {}), ...(typeof startDate === "string" ? { startDate } : {}) } };
}

function settingsFields({ recipients, schedule }: Delivery) {
  return { recipients, ...(schedule.frequency ? { sendFrequency: schedule.frequency } : {}),
    ...(schedule.startDate ? { sendStartDate: schedule.startDate } : {}), sendDay: schedule.day, sendTime: schedule.time, sendTimezone: schedule.timezone };
}

/** Callers authenticate the account and authorize access to the selected team. */
export async function handleDeliverySettings(req: Request, env: Env, target: DeliveryTarget, announce: Announce = silent): Promise<Response> {
  if (req.method === "GET") {
    if (target.kind === "team") {
      const delivery = await getTeamDelivery(env, target.organizationId);
      const reportFormat = await getTeamReportFormat(env, target.organizationId);
      return Response.json({ ...settingsFields(delivery), defaultRecipients: delivery.defaultRecipients,
        ...(reportFormat === "workbook" ? { reportFormat } : {}) });
    }
    const delivery = await getEffectiveDelivery(env, target);
    return Response.json({ ...settingsFields(delivery), managed: delivery.managed });
  }
  if (req.method !== "POST") return Response.json({ error: "method not allowed" }, { status: 405 });
  if (target.kind === "personal" && await orgIdForUser(env, target.userId)) {
    return Response.json({ error: "your team manager controls timesheet delivery" }, { status: 403 });
  }
  const input: unknown = await req.json().catch(() => ({}));
  const delivery = parseDelivery(input);
  if (typeof delivery === "string") return Response.json({ error: delivery }, { status: 400 });
  const reportFormat = target.kind === "team" && input !== null && typeof input === "object" && "reportFormat" in input
    ? input.reportFormat : undefined;
  if (reportFormat !== undefined && reportFormat !== "per-member" && reportFormat !== "workbook") {
    return Response.json({ error: "invalid team report format" }, { status: 400 });
  }
  const { recipients, schedule } = delivery;
  const [table, column, id] = target.kind === "team"
    ? ["org_settings", "organizationId", target.organizationId]
    : ["user_settings", "userId", target.userId];
  const writes = [env.DB.prepare(
    `INSERT INTO ${table} (${column}, mail_to, send_day, send_time, send_timezone, send_frequency, send_start_date) VALUES (?, ?, ?, ?, ?, ?, ?)
     ON CONFLICT(${column}) DO UPDATE SET mail_to = excluded.mail_to, send_day = excluded.send_day,
       send_time = excluded.send_time, send_timezone = excluded.send_timezone, send_frequency = excluded.send_frequency,
       send_start_date = excluded.send_start_date`,
  ).bind(id, recipients.join("\n"), schedule.day, schedule.time, schedule.timezone, schedule.frequency ?? "monthly", schedule.startDate ?? null)];
  if (target.kind === "team" && reportFormat !== undefined) {
    writes.push(env.DB.prepare("UPDATE org_settings SET report_format = ? WHERE organizationId = ?")
      .bind(reportFormat, target.organizationId));
  }
  const previous = target.kind === "team" ? await getTeamDelivery(env, target.organizationId) : await getEffectiveDelivery(env, target);
  await env.DB.batch(writes);
  // The timezone decides which day a session belongs to. Nothing else here shows on a timesheet.
  if (previous.schedule.timezone !== schedule.timezone) {
    announce(target.kind === "team" ? { team: target.organizationId } : [target.userId], ["sessions"], { push: false });
  }
  return Response.json({ ok: true, ...settingsFields(delivery) });
}
