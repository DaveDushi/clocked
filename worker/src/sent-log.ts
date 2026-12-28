import { getSetting, setSetting } from "./settings.js";
import type { Env } from "./types";

// When each timesheet was last emailed, for display only. `sent_reports` decides whether a
// scheduled send still has to run, so a manual send must not write there.
type Owner = { kind: "team" | "personal"; id: string };

const keyFor = (owner: Owner, period: string) =>
  `${owner.kind === "team" ? "org" : "user"}:${owner.id}:sent:${period}`;

/** Member id to ISO time of the last email for `period`. */
export async function readSent(env: Env, owner: Owner, period: string): Promise<Record<string, string>> {
  const raw = await getSetting(env, keyFor(owner, period));
  if (!raw) return {};
  try {
    const parsed: unknown = JSON.parse(raw);
    return parsed && typeof parsed === "object"
      ? Object.fromEntries(Object.entries(parsed).filter((entry): entry is [string, string] => typeof entry[1] === "string"))
      : {};
  } catch {
    return {};
  }
}

/** The email has already gone out, so a failure here is logged instead of thrown. */
export async function recordSent(env: Env, owner: Owner, period: string, userIds: readonly string[], now = new Date()): Promise<void> {
  try {
    const sent = await readSent(env, owner, period);
    for (const id of userIds) sent[id] = now.toISOString();
    await setSetting(env, keyFor(owner, period), JSON.stringify(sent));
  } catch (error) {
    console.error("recordSent failed:", String(error instanceof Error ? error.message : error));
  }
}
