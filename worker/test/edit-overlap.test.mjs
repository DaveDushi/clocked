import assert from "node:assert/strict";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { dashboardResponse } from "../.tmp-test/dashboard.js";
import { createWorkspaceModel } from "../.tmp-test/workspace-model.js";

const html = await dashboardResponse().text();
const script = html.match(/<script>\s*([\s\S]*?)<\/script>/)[1];
const between = (start, end) => script.slice(script.indexOf(start), script.indexOf(end, script.indexOf(start)));
const segment = (id, date, start, end) => {
  const minutes = (clock) => Number(clock.slice(0, 2)) * 60 + Number(clock.slice(3));
  return { id, date, start, end, startMin: minutes(start), endMin: end === "00:00" ? 1440 : minutes(end) };
};

function harness(fields, sessions, editing = "") {
  const elements = { editSave: { textContent: "Add time" }, editMsg: { textContent: "" }, dlgDay: { open: false } };
  for (const [id, value] of Object.entries(fields)) elements[id] = { value, checked: value };
  const saves = [];
  const context = {
    $: (id) => elements[id], ws: { version: 1, page: "timesheets", period: "2026-09", edit: { id: editing, armed: false, overlap: "" } },
    wsModel: createWorkspaceModel(), wsDayData: () => ({ sessions }), wsLocalDate: () => "2026-10-22", wsCanEdit: () => true, wsCanAdd: () => true,
    wsActiveView: () => ({ async edit(method, body) { saves.push({ method, body }); return true; } }),
    wsCloseDialog() {}, wsAfterEdit() {}, wsToast() {}, wsShowMonth() {},
  };
  runInNewContext(between("function wsFeedback(", "// ---- data ----") + between("function wsEditOverlap(", "async function wsRemoveSession("), context);
  return { context, saves, message: () => elements.editMsg.textContent, submit: () => context.wsSubmitEdit({ preventDefault() {} }) };
}
const overnight = { editDate: "2026-09-01", editStart: "22:00", editEnd: "03:00", editOvernight: true };

test("overnight time warns about sessions after midnight, names their day and saves on the second try", async () => {
  const h = harness(overnight, [segment("late", "2026-09-02", "02:00", "05:00")]);
  await h.submit();
  assert.equal(h.saves.length, 0);
  assert.match(h.message(), /overlaps time already recorded from 02:00 to 05:00 on Wed, Sep 2/);
  assert.match(h.message(), /Select Add time again to keep it/);
  await h.submit();
  assert.equal(h.saves.length, 1);
  assert.equal(h.saves[0].method, "POST");
  assert.equal(h.saves[0].body.overnight, true);
  assert.equal(h.saves[0].body.timezone, Intl.DateTimeFormat().resolvedOptions().timeZone);
});

test("only real overlaps warn", () => {
  const clash = (fields, sessions, editing) => harness(fields, sessions, editing).context.wsEditOverlap("2026-09-01", fields.editStart, fields.editEnd, fields.editOvernight)?.id;
  assert.equal(clash(overnight, [segment("evening", "2026-09-01", "21:00", "00:00")]), "evening");
  assert.equal(clash(overnight, [segment("touching", "2026-09-02", "03:00", "05:00")]), undefined);
  assert.equal(clash(overnight, [segment("morning", "2026-09-01", "02:00", "05:00")]), undefined, "the same clock time a day earlier");
  assert.equal(clash(overnight, [segment("itself", "2026-09-02", "00:00", "03:00")], "itself"), undefined);
  const daytime = { editStart: "09:00", editEnd: "12:00", editOvernight: false };
  assert.equal(clash(daytime, [segment("next-day", "2026-09-02", "09:00", "12:00")]), undefined);
  assert.equal(clash(daytime, [segment("same-day", "2026-09-01", "11:00", "13:00")]), "same-day");
});

test("changing the times after a warning checks again", async () => {
  const h = harness(overnight, [segment("late", "2026-09-02", "02:00", "05:00")]);
  await h.submit();
  h.context.$("editEnd").value = "04:00";
  await h.submit();
  assert.equal(h.saves.length, 0);
});
