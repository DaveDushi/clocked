import { dutyEnabled, teamDutyEnabled } from "./worker-permissions.js";
import type { Env } from "./types";
import { silent, type Announce } from "./live.js";
import { getPrimaryMembership, isManagerOf, type PrimaryMembership } from "./memberships.js";

export type DutyDocument = {
  id: string; start: string; end: string; kind: string; filename: string; mime: string; size: number;
};

const columns = "d.id, d.start, d.end, d.kind, d.filename, d.mime, d.size";
const limit = 5 * 1024 * 1024;
const error = (message: string, status = 400) => Response.json({ error: message }, { status });

export async function ownDocuments(env: Env, userId: string) {
  return (await env.DB.prepare(`SELECT ${columns} FROM tzav8_document d WHERE d.user_id = ?`)
    .bind(userId).all<DutyDocument>()).results;
}

// A document stays with the membership that received it, even after a change of employer.
// `primary` follows the same rule as in dutyEnabled.
export async function payrollDocuments(env: Env, userId: string, dates: string[], orgId?: string, primary?: PrimaryMembership | null) {
  if (!dates.length) return [];
  const membership = orgId
    ? await env.DB.prepare("SELECT id FROM member WHERE organizationId = ? AND userId = ?").bind(orgId, userId).first<{id: string}>()
    : primary === undefined ? await getPrimaryMembership(env, userId) : primary;
  if (orgId && !membership) return [];
  const docs = await env.DB.prepare(`SELECT ${columns} FROM tzav8_document d
    WHERE user_id = ? AND membership_id IS ? AND start <= ? AND end >= ? ORDER BY start, kind, id`)
    .bind(userId, membership?.id ?? null, dates[dates.length - 1], dates[0]).all<DutyDocument>();
  return docs.results.filter(d => dates.some(date => d.start <= date && date <= d.end));
}

export async function readDocument(env: Env, doc: DutyDocument) {
  const parts = await env.DB.prepare("SELECT data FROM tzav8_part WHERE document_id = ? ORDER BY part")
    .bind(doc.id).all<{ data: string }>();
  const bytes = new Uint8Array(doc.size);
  let offset = 0;
  for (const part of parts.results) {
    const binary = atob(part.data);
    for (let i = 0; i < binary.length; i++) bytes[offset++] = binary.charCodeAt(i);
  }
  if (offset !== doc.size) throw new Error("Incomplete reserve duty document");
  return bytes;
}

export async function handleDocument(req: Request, env: Env, userId: string, announce: Announce = silent) {
  const params = new URL(req.url).searchParams;
  const id = params.get("id") ?? "";
  if (req.method === "GET") {
    const doc = await env.DB.prepare(`SELECT ${columns}, d.user_id, m.organizationId FROM tzav8_document d
      LEFT JOIN member m ON m.id = d.membership_id AND m.userId = d.user_id WHERE d.id = ?`)
      .bind(id).first<DutyDocument & {user_id: string; organizationId: string | null}>();
    if (!doc || (doc.user_id !== userId && (!doc.organizationId || !await teamDutyEnabled(env, doc.organizationId) || !await isManagerOf(env, userId, doc.organizationId)))) {
      return error("Document not found.", 404);
    }
    return new Response(await readDocument(env, doc), { headers: {
      "Content-Type": doc.mime, "Cache-Control": "private, no-store",
      "Content-Disposition": "attachment; filename*=UTF-8''" + encodeURIComponent(doc.filename).replace(/'/g, "%27"),
    } });
  }
  if (!await dutyEnabled(env, userId)) return error("Tzav 8 is disabled.", 403);
  if (req.method === "DELETE") {
    const { meta } = await env.DB.prepare("DELETE FROM tzav8_document WHERE id = ? AND user_id = ?").bind(id, userId).run();
    if (meta.changes) announce([userId], ["sessions"], { push: false });
    return Response.json({ ok: true });
  }
  if (req.method !== "POST") return error("Unsupported method.", 405);
  const start = params.get("start"), end = params.get("end"), kind = params.get("kind");
  if (!start || !end || !kind || !["callup", "notice", "completion", "other"].includes(kind)) return error("Choose a range and document type.");
  const membership = await getPrimaryMembership(env, userId);
  const range = await env.DB.prepare("SELECT 1 FROM tzav8 WHERE user_id = ? AND start = ? AND end = ? AND membership_id IS ?")
    .bind(userId, start, end, membership?.id ?? null).first();
  if (!range) return error("Save your duty dates first.", 404);
  const length = Number(req.headers.get("content-length"));
  if (!length || length > limit) return error("Choose a file up to 5 MB.", 413);
  const bytes = new Uint8Array(await req.arrayBuffer());
  if (bytes.length !== length) return error("Incomplete file.");
  const signature = Array.from(bytes.subarray(0, 8)).join(",");
  const format = signature.startsWith("37,80,68,70,45,") ? ["application/pdf", "pdf"]
    : signature.startsWith("255,216,255,") ? ["image/jpeg", "jpg"]
    : signature === "137,80,78,71,13,10,26,10" ? ["image/png", "png"] : null;
  if (!format) return error("Choose a PDF, JPEG or PNG file.");
  const name = (params.get("name") || "").replace(/\.[^.]*$/, "").replace(/[^\p{L}\p{N} _-]/gu, "").slice(0, 100);
  const filename = (name || kind) + "." + format[1];
  const key = crypto.randomUUID();
  const statements = [env.DB.prepare(`INSERT INTO tzav8_document
    (id, user_id, start, end, membership_id, kind, filename, mime, size) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`)
    .bind(key, userId, start, end, membership?.id ?? null, kind, filename, format[0], bytes.length)];
  const chunk = 512 * 1024;
  for (let offset = 0; offset < bytes.length; offset += chunk) {
    const part = bytes.subarray(offset, offset + chunk);
    let binary = "";
    for (let i = 0; i < part.length; i += 8192) binary += String.fromCharCode(...part.subarray(i, i + 8192));
    statements.push(env.DB.prepare("INSERT INTO tzav8_part VALUES (?, ?, ?)").bind(key, offset / chunk, btoa(binary)));
  }
  await env.DB.batch(statements);
  announce([userId], ["sessions"], { push: false });
  return Response.json({ id: key }, { status: 201 });
}
