import { test } from "node:test";
import assert from "node:assert/strict";
import { runInNewContext } from "node:vm";
import { WORKSPACE_SCRIPT } from "../.tmp-test/workspace-script.js";

test("duty editor previews the assigned workweek and retries only failed files", async () => {
  const elements = {};
  const $ = id => elements[id] ??= {
    value: "", get valueAsNumber() { return Date.parse(this.value); },
    querySelector() { return this; }, click() {}, focus() {}, scrollIntoView() {},
  };
  const calls = [];
  let fail = true;
  const fetch = async (path, options) => {
    if (!options) return Response.json({ ranges: [], weekdays: "12347" });
    if (path.includes("document")) {
      const kind = new URL(path, "https://example.test").searchParams.get("kind");
      calls.push(kind);
      if (kind === "completion" && fail) return Response.json({ error: "Upload failed" }, { status: 500 });
      return Response.json({ id: kind });
    }
    calls.push("dates");
    return Response.json([{ ...JSON.parse(options.body), weekdays: "12347", documents: [] }]);
  };
  const script = WORKSPACE_SCRIPT.slice(WORKSPACE_SCRIPT.indexOf("const dutyKinds"), WORKSPACE_SCRIPT.indexOf("function wsTeamHtml"));
  const ws = { mode: "worker", period: "2026-12", months: new Map([["2026-12", {}]]) };
  const open = runInNewContext(script + "\ndutyEditor", {
    $, fetch, URLSearchParams, ws,
    wsEsc: String, wsIsTeam: () => false, wsLoadPage() {}, wsOpenDialog() {},
    wsFeedback(id, text) { $(id).textContent = text; },
  });
  const tick = () => new Promise(resolve => setImmediate(resolve));
  open();
  await tick();
  $("dutyStart").value = "2026-12-04";
  $("dutyStart").onchange();
  $("dutyEnd").value = "2026-12-06";
  $("dutyEnd").onchange();
  assert.match($("dutySummary").innerHTML, /1 workday</);
  assert.match($("dutyFiles").innerHTML, /Call-up order.*צו קריאה/);
  for (const pick of ["callup", "notice", "completion"]) {
    $("dutyFiles").onclick({ target: { closest: () => ({ dataset: { pick } }) } });
    $("dutyPick").files = [new File(["%PDF-1.4"], pick + ".pdf")];
    $("dutyPick").onchange();
  }
  const submit = () => $("dutyForm").onsubmit({ preventDefault() {} });
  submit();
  await tick();
  assert.equal(ws.months.size, 0, "saved dates change the hours, so loaded months are dropped");
  assert.match($("dutyMsg").textContent, /Upload failed/);
  assert.equal($("dutySave").textContent, "Upload 1 file");
  fail = false;
  submit();
  await tick();
  assert.deepEqual(calls, ["dates", "callup", "notice", "completion", "completion"]);
  assert.equal($("dutySave").textContent, "Done");
});
