import { includeTeamProjects } from "./projects.js";
import { getEffectiveSessionScope, getTeamSessionScope, teamHistories, teamScope } from "./team-scope.js";
import { getTimePolicy } from "./time-policy.js";
import { teamDutyEnabled } from "./worker-permissions.js";
import type { Env } from "./types";
import { payrollDocuments, readDocument, type DutyDocument } from "./tzav8-documents.js";
import { sendEmail } from "./email-provider.js";
import { buildTimesheet, formatHours, vacationDates, type HoursReport } from "./report.js";
import { recordSent } from "./sent-log.js";
import { reportPeriodTitle } from "./time.js";
import { getTeamReportFormat, listDeliveries, listSchedules } from "./delivery.js";
import { isScheduleDue, periodForSchedule, type SendSchedule } from "./schedule.js";
import { getPrimaryMembership } from "./memberships.js";
import { buildTeamWorkbook, timesheetCsvRows, type TeamSheetPreview, type WorkbookMember } from "./team-workbook.js";

/**
 * Referral footer on outgoing timesheets. These land in clients'/managers'
 * inboxes every month, so a small, tasteful "sent by clocked" line is the
 * product's best organic growth loop. UTM tags attribute the traffic.
 */
const MARKETING_URL =
  "https://clocked.easytomanage.com/?utm_source=timesheet_email&utm_medium=email&utm_campaign=footer";
const MARKETING_FOOTER_TEXT =
  "— Sent automatically by clocked, automatic time tracking for Windows. https://clocked.easytomanage.com";

function esc(s: string): string {
  return s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);
}

/**
 * Render a tidy HTML timesheet summary (plus a plain-text fallback) from the
 * structured hours report. Stat tiles up top, then one row per calendar day:
 * worked days show their hours, empty work days are flagged as vacation, and
 * weekends without hours are omitted. The full breakdown rides along as a CSV
 * attachment.
 */
function renderReportEmail(
  period: string,
  report: HoursReport,
  projects: { name: string; minutes: number }[],
): { html: string; text: string } {
  const title = reportPeriodTitle(period);
  const total = formatHours(report.totalMinutes);
  const worked = report.activeDays;
  const vacation = vacationDates(report.days).length;
  const accounting = report.paidLunchMinutes === undefined ? "" :
    `Includes ${formatHours(report.paidLunchMinutes)} paid lunch. Regular hours: ${formatHours(report.totalMinutes - (report.overtimeMinutes ?? 0))}. Overtime: ${formatHours(report.overtimeMinutes ?? 0)}.`;

  const tile = (value: string, label: string) => `
    <td style="padding:0 8px;">
      <div style="background:#f4f5f7;border-radius:10px;padding:14px 18px;text-align:center;">
        <div style="font-size:22px;font-weight:700;color:#111827;line-height:1;">${value}</div>
        <div style="font-size:12px;color:#6b7280;margin-top:6px;text-transform:uppercase;letter-spacing:.04em;">${label}</div>
      </div>
    </td>`;

  const projectRows = projects
    .map(
      (p) =>
        `<tr><td style="padding:6px 0;border-bottom:1px solid #f0f1f3;color:#111827;">${esc(p.name)}</td>` +
        `<td style="padding:6px 0;border-bottom:1px solid #f0f1f3;text-align:right;color:#6b7280;">${formatHours(p.minutes)}</td></tr>`,
    )
    .join("");
  const projectBlock =
    projects.length > 0
      ? `<tr><td style="padding:8px 28px 4px;font-size:13px;font-weight:600;color:#111827;">By project</td></tr>
    <tr><td style="padding:0 28px 12px;">
      <table role="presentation" width="100%" cellpadding="0" cellspacing="0">${projectRows}</table>
    </td></tr>`
      : "";

  const html = `<!doctype html>
<html>
<body style="margin:0;background:#f0f1f3;padding:24px;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;">
  <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="max-width:560px;margin:0 auto;background:#ffffff;border-radius:14px;overflow:hidden;box-shadow:0 1px 3px rgba(0,0,0,.08);">
    <tr><td style="padding:26px 28px 18px;">
      <div style="font-size:13px;color:#6b7280;letter-spacing:.04em;text-transform:uppercase;">Timesheet</div>
      <div style="font-size:24px;font-weight:700;color:#111827;margin-top:2px;">${esc(title)}</div>
    </td></tr>
    <tr><td style="padding:0 20px 4px;">
      <table role="presentation" width="100%" cellpadding="0" cellspacing="0"><tr>
        ${tile(total, "Total hours")}
        ${tile(String(worked), worked === 1 ? "Day worked" : "Days worked")}
        ${report.tzav8 ? tile(String(report.tzav8.length), "Tzav 8 days") : ""}
        ${tile(String(vacation), vacation === 1 ? "Vacation day" : "Vacation days")}
      </tr></table>
    </td></tr>
    ${accounting ? `<tr><td style="padding:12px 28px;font-size:13px;color:#6b7280;">${esc(accounting)}</td></tr>` : ""}
    ${projectBlock}
    <tr><td style="padding:20px 28px 8px;color:#9ca3af;font-size:12px;">
      The full day-by-day breakdown is attached as <strong>clocked-${esc(period)}.csv</strong>.
    </td></tr>
    <tr><td style="padding:0 28px 22px;">
      <div style="border-top:1px solid #f0f1f3;padding-top:14px;font-size:11px;color:#b6bcc6;line-height:1.5;">
        Sent automatically by <a href="${MARKETING_URL}" style="color:#9ca3af;text-decoration:none;font-weight:600;">clocked</a> — automatic time tracking for Windows. No timers, no screenshots.
      </div>
    </td></tr>
  </table>
</body>
</html>`;

  const textProjects =
    projects.length > 0
      ? [
          ``,
          `By project:`,
          ...projects.map((p) => `  ${p.name}: ${formatHours(p.minutes)}`),
        ]
      : [];

  const text = [
    `Timesheet — ${title}`,
    ``,
    `Total hours: ${total}`,
    ...(accounting ? [accounting] : []),
    `Days worked: ${worked}`,
    ...(report.tzav8 ? [`Tzav 8 days: ${report.tzav8.length}`] : []),
    `Vacation days: ${vacation}`,
    ...textProjects,
    ``,
    `Full day-by-day breakdown attached as clocked-${period}.csv.`,
    ``,
    MARKETING_FOOTER_TEXT,
  ].join("\n");

  return { html, text };
}

type PayrollFile = { doc: DutyDocument; filename: string };
const maxAttachments = 15 * 1024 * 1024;
const tooLarge = "Attachments exceed 15 MB. Select fewer members or use smaller documents.";

function payrollFiles(documents: DutyDocument[], employee: string): PayrollFile[] {
  return documents.map((doc, i) => ({
    doc, filename: [employee, "tzav8", doc.start, doc.end, doc.kind, i + 1].join("-") + "." + doc.filename.split(".").pop(),
  }));
}

async function attachFiles(env: Env, files: PayrollFile[], attachments: { filename: string; content: Uint8Array; contentType: string }[]) {
  const size = attachments.reduce((sum, file) => sum + file.content.length, 0);
  if (files.length && size + files.reduce((sum, file) => sum + file.doc.size, 0) > maxAttachments) return false;
  for (const { doc, filename } of files) {
    attachments.push({ filename, content: await readDocument(env, doc), contentType: doc.mime });
  }
  return true;
}

export interface SendResult {
  ok: boolean;
  period: string;
  rows: number;
  skipped?: boolean;
  error?: string;
}

/**
 * Build and email one account's report for `period`. Unless `force` is set
 * (manual test), skips (period, user, scope) entries already in `sent_reports`
 * and records successful submission there. Recipient is the
 * user's `mail_to` override, falling back to their account email.
 *
 * Sends through the configured email provider from the verified MAIL_FROM domain.
 */
export async function buildAndSendReport(
  env: Env,
  period: string,
  opts: { force: boolean; userId: string; to: string[]; timezone?: string; organizationId?: string },
): Promise<SendResult> {
  const { userId, to } = opts;
  const timezone = opts.timezone ?? env.REPORT_TZ;

  if (!to.length) {
    return { ok: false, period, rows: 0, error: "no recipients" };
  }

  if (!opts.force) {
    const existing = await env.DB.prepare(
      "SELECT period FROM sent_reports WHERE period = ? AND userId = ? AND scope = ?",
    )
      .bind(period, userId, opts.organizationId ?? "")
      .first();
    if (existing) return { ok: true, period, rows: 0, skipped: true };
  }

  const scope = opts.organizationId
    ? await getTeamSessionScope(env, userId, opts.organizationId)
    : await getEffectiveSessionScope(env, userId);
  if (!scope) return { ok: false, period, rows: 0, error: "user is not in your organization" };
  const organizationId = opts.organizationId ?? (scope.kind === "team" ? (await getPrimaryMembership(env, userId))?.organizationId : undefined);
  const { csv, report, projects } = await buildTimesheet({ env, period, userId, timezone, scope, organizationId,
    includeProjects: !organizationId || await includeTeamProjects(env,organizationId) });
  const rows = csv ? csv.trimEnd().split("\n").length : 0;
  const body =
    rows > 0
      ? renderReportEmail(period, report, projects)
      : {
          html: undefined,
          text: `No sessions recorded for this period.\n\n${MARKETING_FOOTER_TEXT}`,
        };

  const attachments = rows ? [{
    content: new TextEncoder().encode(csv), filename: `clocked-${period}.csv`, contentType: "text/csv; charset=utf-8",
  }] : [];
  const files = payrollFiles(await payrollDocuments(env, userId, report.tzav8 ?? [], organizationId), "clocked");
  if (!await attachFiles(env, files, attachments)) return { ok: false, period, rows, error: tooLarge };
  const sent = await sendEmail(env, {
    to,
    subject: `Hours — ${reportPeriodTitle(period)}`,
    html: body.html,
    text: body.text,
    attachments: attachments.length ? attachments : undefined,
  });
  // A refused recipient stays refused and a retry would email the others again, so a partial scheduled send is recorded.
  if (!sent.ok && (opts.force || !sent.partial)) return { ok: false, error: sent.error, period, rows };

  if (!opts.force) {
    await env.DB.prepare(
      "INSERT OR IGNORE INTO sent_reports (period, userId, scope, sent_utc) VALUES (?, ?, ?, ?)",
    )
      .bind(period, userId, opts.organizationId ?? "", new Date().toISOString())
      .run();
  }
  if (!sent.ok) return { ok: false, error: sent.error, period, rows };
  await recordSent(env, { kind: "personal", id: userId }, period, [userId]);

  return { ok: true, period, rows };
}

type TeamReportOptions = { force: boolean; userIds: readonly string[]; to: string[]; timezone: string; organizationId: string };
type TeamReport =
  | { ok: false; error: string }
  | { ok: true; rows: number; userIds: string[]; message: Parameters<typeof sendEmail>[1]; previewFiles: { filename: string; sheets: TeamSheetPreview[] }[] };

export async function buildTeamReport(
  env: Env,
  period: string,
  opts: TeamReportOptions,
): Promise<TeamReport> {
  const { organizationId } = opts;
  const [organization, members] = await Promise.all([
    env.DB.prepare("SELECT name, metadata FROM organization WHERE id = ?")
      .bind(organizationId).first<{ name: string; metadata: string | null }>(),
    env.DB.prepare(
      "SELECT u.id, u.name, u.email, m.role FROM member m JOIN user u ON u.id = m.userId WHERE m.organizationId = ?",
    ).bind(organizationId).all<{ id: string; name: string; email: string; role: string }>(),
  ]);
  const byId = new Map((members.results ?? []).map((member) => [member.id, member]));
  if (!organization || !opts.userIds.every((id) => byId.has(id))) {
    return { ok: false, error: "selection includes someone outside your team" };
  }
  const sent = opts.force ? [] : (await env.DB.prepare(
    "SELECT userId FROM sent_reports WHERE period = ? AND scope = ? AND userId IN (SELECT value FROM json_each(?))",
  ).bind(period, opts.organizationId, JSON.stringify(opts.userIds)).all<{ userId: string }>()).results;
  const alreadySent = new Set(sent.map(row => row.userId));
  const pending = opts.userIds.filter(id => !alreadySent.has(id));
  const [format, includeProjects, policy, dutyOn, histories] = await Promise.all([
    getTeamReportFormat(env, organizationId),
    includeTeamProjects(env, organizationId),
    getTimePolicy(env, organizationId),
    teamDutyEnabled(env, organizationId),
    teamHistories(env, organizationId, pending),
  ]);
  const files: PayrollFile[] = [];
  const totals = new Map<string|null,{name:string;minutes:number}>();
  const workbookMembers: WorkbookMember[] = [];
  const workbookFilename = `clocked-${period}-team.xlsx`;
  const title = `${organization.name} - ${reportPeriodTitle(period)}`;
  const previewFiles: { filename: string; sheets: TeamSheetPreview[] }[] = [];
  const attachments: { filename: string; content: Uint8Array; contentType: string }[] = [];
  const summaries: { userId: string; label: string; hours: string; filename: string | null; hasSessions: boolean }[] = [];
  let rows = 0;
  const loadMember = async (userId: string) => {
    const member = byId.get(userId);
    const history = histories.get(userId);
    if (!member || !history) return null;
    const scope = teamScope({ role: member.role, metadata: organization.metadata }, history, organizationId);
    const { csv, report, projects } = await buildTimesheet({
      env, period, userId, timezone: opts.timezone, scope, organizationId, includeProjects, policy, dutyOn,
    });
    const documents = await payrollDocuments(env, userId, report.tzav8 ?? [], organizationId);
    return { member, csv, report, projects, documents };
  };
  // Promise.all preserves selection order, which also determines attachment numbers.
  const batchSize = 5;
  for (let i = 0; i < pending.length; i += batchSize) {
    const batch = await Promise.all(pending.slice(i, i + batchSize).map(loadMember));
    for (const entry of batch) {
      if (!entry) return { ok: false, error: "user is not in your organization" };
      const { member, csv, report, projects, documents } = entry;
      const userId = member.id;
      for (const p of projects) totals.set(p.id,{name:p.name,minutes:p.minutes+(totals.get(p.id)?.minutes ?? 0)});
      const safeName = (member.name || member.email).normalize("NFKC").replace(/[^\p{L}\p{N}._-]+/gu, "-").slice(0, 80) || "member";
      files.push(...payrollFiles(documents, (summaries.length + 1) + "-" + safeName));
      if (format === "workbook") workbookMembers.push({ name: member.name, email: member.email, csv, report, projects });
      const filename = format === "workbook" ? workbookFilename : csv ? `clocked-${period}-${summaries.length + 1}-${safeName}.csv` : null;
      if (filename) {
        if (format === "per-member") {
          attachments.push({ filename, content: new TextEncoder().encode(csv), contentType: "text/csv; charset=utf-8" });
          previewFiles.push({ filename, sheets: [{ name: member.name, rows: timesheetCsvRows(csv) }] });
        }
        rows += csv.trimEnd().split("\n").length;
      }
      summaries.push({ userId, label: `${member.name} <${member.email}>`, hours: formatHours(report.totalMinutes) + (report.tzav8 ? " / Tzav 8 days: " + report.tzav8.length : ""), filename, hasSessions: csv.length > 0 });
    }
  }
  if (workbookMembers.length) {
    const workbook = buildTeamWorkbook({ title, timezone: opts.timezone, members: workbookMembers });
    attachments.push({ filename: workbookFilename, content: workbook.content,
      contentType: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" });
    previewFiles.push({ filename: workbookFilename, sheets: workbook.sheets });
  }
  if (!await attachFiles(env, files, attachments)) return { ok: false, error: tooLarge };
  for (const file of files) previewFiles.push({ filename: file.filename, sheets: [] });
  const explanation = (format === "workbook" ? "One Excel workbook is attached, with a Summary tab and a detailed tab for each employee." : "One CSV per member with recorded sessions or Tzav 8 days is attached.") +
    " Members without sessions are listed below." + (files.length ? " Tzav 8 documents attached: " + files.length + "." : "");
  const byProject = totals.size ? ["By project", ...[...totals.values()].map(p => p.name + ": " + formatHours(p.minutes))] : [];
  const text = [title, "", explanation, ...byProject, "", ...summaries.map((s) =>
    `${s.label}: ${s.hours}${s.hasSessions ? "" : " - No sessions recorded"}${s.filename ? ` - ${s.filename}` : ""}`), "", MARKETING_FOOTER_TEXT].join("\n");
  const html = `<html><body style="font-family:Arial,sans-serif;color:#111827"><h1>${esc(title)}</h1><p>${explanation}</p>` +
    `<table cellpadding="8"><thead><tr><th align="left">Member</th><th align="right">Hours</th><th align="left">File</th></tr></thead><tbody>` +
    summaries.map((s) => `<tr><td>${esc(s.label)}</td><td align="right">${s.hours}</td><td>${esc(s.filename ?? "No sessions recorded")}</td></tr>`).join("") +
    `</tbody></table><p>${byProject.map(line => esc(line)).join("<br>")}</p><p>${esc(MARKETING_FOOTER_TEXT)}</p></body></html>`;
  return { ok: true, rows, userIds: summaries.map((s) => s.userId), previewFiles, message: {
    to: opts.to, subject: `Team hours - ${title}`, text, html, attachments: attachments.length ? attachments : undefined,
  } };
}

export async function buildAndSendTeamReport(env: Env, period: string, opts: TeamReportOptions): Promise<SendResult> {
  if (!opts.to.length) return { ok: false, period, rows: 0, error: "no recipients" };
  const prepared = await buildTeamReport(env, period, opts);
  if (!prepared.ok) return { ...prepared, period, rows: 0 };
  const { rows, userIds, message } = prepared;
  if (!userIds.length) return { ok: true, period, rows: 0, skipped: true };
  const sent = await sendEmail(env, message);
  if (!sent.ok && (opts.force || !sent.partial)) return { ok: false, error: sent.error, period, rows };
  if (!opts.force) {
    await env.DB.batch(userIds.map((userId) => env.DB.prepare(
      "INSERT OR IGNORE INTO sent_reports (period, userId, scope, sent_utc) VALUES (?, ?, ?, ?)",
    ).bind(period, userId, opts.organizationId, new Date().toISOString())));
  }
  if (!sent.ok) return { ok: false, error: sent.error, period, rows };
  await recordSent(env, { kind: "team", id: opts.organizationId }, period, userIds);
  return { ok: true, period, rows };
}

/** Operator inbox: sales leads and new-signup approvals. */
export const ADMIN_INBOX = "ddusi@easytomanage.com";

/** Send auth/transactional mail through the configured provider. */
export async function sendAuthEmail(
  env: Env,
  opts: { to: string; subject: string; text: string; html: string },
): Promise<{ ok: boolean; error?: string }> {
  return sendEmail(env, { ...opts, to: [opts.to] });
}

export interface AccessRequest {
  name: string;
  email: string;
  kind: "individual" | "team";
  company?: string;
  teamSize?: string;
  message?: string;
}

/**
 * Email an access request to the operator inbox. Sends from the
 * verified MAIL_FROM domain with
 * the lead's own address as reply-to, so hitting reply reaches them directly.
 */
export async function sendAccessRequest(
  env: Env,
  lead: AccessRequest,
): Promise<{ ok: boolean; error?: string }> {
  const fields: [string, string][] = [
    ["Name", lead.name],
    ["Email", lead.email],
    ["Access", lead.kind === "team" ? "Team" : "Individual"],
    ["Company", lead.company || "—"],
    ["Team size", lead.teamSize || "—"],
  ];

  const html = `<!doctype html>
<html>
<body style="margin:0;background:#f0f1f3;padding:24px;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;">
  <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="max-width:560px;margin:0 auto;background:#ffffff;border-radius:14px;overflow:hidden;box-shadow:0 1px 3px rgba(0,0,0,.08);">
    <tr><td style="padding:26px 28px 8px;">
      <div style="font-size:13px;color:#6b7280;letter-spacing:.04em;text-transform:uppercase;">New access request</div>
      <div style="font-size:22px;font-weight:700;color:#111827;margin-top:2px;">${esc(lead.name)}</div>
    </td></tr>
    <tr><td style="padding:8px 28px 4px;">
      <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="font-size:14px;color:#111827;">
        ${fields
          .map(
            ([k, v]) =>
              `<tr><td style="padding:6px 0;color:#6b7280;width:120px;">${esc(k)}</td><td style="padding:6px 0;">${esc(v)}</td></tr>`,
          )
          .join("")}
      </table>
    </td></tr>
    <tr><td style="padding:16px 28px 26px;">
      <div style="font-size:12px;color:#6b7280;text-transform:uppercase;letter-spacing:.04em;margin-bottom:6px;">Message</div>
      <div style="font-size:14px;color:#111827;line-height:1.6;white-space:pre-wrap;">${esc(lead.message || "—")}</div>
    </td></tr>
  </table>
</body>
</html>`;

  const text = [
    `New access request`,
    ``,
    `Name: ${lead.name}`,
    `Email: ${lead.email}`,
    `Access: ${lead.kind === "team" ? "Team" : "Individual"}`,
    `Company: ${lead.company || "—"}`,
    `Team size: ${lead.teamSize || "—"}`,
    ``,
    `Message:`,
    lead.message || "—",
  ].join("\n");

  return sendEmail(env, {
    to: [ADMIN_INBOX],
    replyTo: lead.email,
    subject: `Clocked access request - ${lead.name}`,
    html,
    text,
  });
}

/** Longer than one report takes to send, and shorter than the first retry mark. */
const CLAIM_MS = 4 * 60_000;

/** Claims the report first, because a slow run can still be sending when the next one starts. */
async function sendScheduled(
  env: Env,
  target: { userId: string } | { organizationId: string },
  period: string,
  send: () => Promise<SendResult>,
) {
  const key = "report-claim:" + period + ("userId" in target ? ":user:" + target.userId : ":team:" + target.organizationId);
  const claimedAt = Date.now();
  let claimed = false;
  let error: string | undefined;
  try {
    claimed = await env.DB.prepare(
      `INSERT INTO settings (key, value) VALUES (?1, ?2)
       ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE CAST(settings.value AS INTEGER) <= ?3 RETURNING value`,
    ).bind(key, String(claimedAt), claimedAt - CLAIM_MS).first() !== null;
    if (!claimed) return;
    const result = await send();
    if (!result.ok && !result.skipped) error = result.error ?? "unknown error";
  } catch (e) {
    error = String(e instanceof Error ? e.message : e);
  }
  if (error !== undefined) {
    console.error("scheduled report failed", { ...target, period, error: error.includes("@") ? "redacted" : error });
  }
  if (!claimed) return;
  try {
    await env.DB.prepare("DELETE FROM settings WHERE key = ? AND value = ?").bind(key, String(claimedAt)).run();
  } catch {
    console.error("scheduled report claim not released", { ...target, period });
  }
}

/** Retry unsent reports at fixed intervals, keeping the original local delivery date. */
export async function sendScheduledReports(env: Env, now: Date): Promise<void> {
  const instants = [0, 5, 15, 60].map(minutes => new Date(now.getTime() - minutes * 60_000));
  const due = new Map<string, Date | null>();
  function dueInstant(schedule: SendSchedule): Date | null {
    const key = JSON.stringify(schedule);
    const cached = due.get(key);
    if (cached !== undefined) return cached;
    const instant = instants.find(t => isScheduleDue(schedule, t)) ?? null;
    due.set(key, instant);
    return instant;
  }

  if (!(await listSchedules(env)).some(dueInstant)) return;
  const users = await listDeliveries(env);
  const teams = new Map<string, typeof users>();
  for (const u of users) {
    const { schedule, recipients } = u;
    const instant = dueInstant(schedule);
    if (!instant) continue;
    if (recipients.length === 0) continue;
    if (u.teamOrganizationId) {
      const members = teams.get(u.teamOrganizationId) ?? [];
      members.push(u);
      teams.set(u.teamOrganizationId, members);
      continue;
    }
    const period = periodForSchedule(schedule, instant);
    await sendScheduled(env, { userId: u.id }, period, () => buildAndSendReport(env, period, {
      force: false,
      userId: u.id,
      to: recipients,
      timezone: schedule.timezone,
    }));
  }
  for (const [organizationId, members] of teams) {
    const first = members[0];
    if (!first) continue;
    const instant = dueInstant(first.schedule);
    if (!instant) continue;
    const period = periodForSchedule(first.schedule, instant);
    await sendScheduled(env, { organizationId }, period, () => buildAndSendTeamReport(env, period, {
      force: false, organizationId, userIds: members.map((member) => member.id),
      to: first.recipients, timezone: first.schedule.timezone,
    }));
  }
}
