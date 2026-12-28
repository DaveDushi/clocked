import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { transformWithEsbuild } from "vite";
import { selectPrimaryMembership } from "../.tmp-test/memberships.js";
import { createTimesheetView } from "../.tmp-test/timesheet-view.js";
import { createWorkspaceModel } from "../.tmp-test/workspace-model.js";

// These functions are written into the page as text. The bundler keeps names by calling a
// __name helper that the page does not have, so one named inner function stops the page.
const serialized = { createWorkspaceModel, createTimesheetView, selectPrimaryMembership };

async function bundledText(fn) {
  const { code } = await transformWithEsbuild(fn.toString(), fn.name + ".js", { keepNames: true, target: "es2022" });
  return runInNewContext(code + ";" + fn.name).toString();
}

for (const [name, fn] of Object.entries(serialized)) {
  test(name + " can be written into the page after bundling", async () => {
    const text = await bundledText(fn);
    assert.doesNotMatch(text, /__name\(/);
    assert.equal(typeof runInNewContext("(" + text + ")"), "function");
  });
}

test("the check notices a named inner arrow", async () => {
  function broken() { const inner = () => 1; return inner(); }
  assert.match(await bundledText(broken), /__name\(/);
});

test("every function written into a page is covered here", () => {
  const src = new URL("../src/", import.meta.url);
  const found = new Set();
  for (const file of readdirSync(src).filter((name) => name.endsWith(".ts"))) {
    const text = readFileSync(new URL(file, src), "utf8");
    for (const [, name] of text.matchAll(/\(\s*(?:"\s*\+\s*|\$\{\s*)([A-Za-z_$][\w$]*)\.toString\(\)/g)) found.add(name);
  }
  assert.deepEqual([...found].sort(), Object.keys(serialized).sort());
});
