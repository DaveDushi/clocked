import assert from "node:assert/strict";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { dashboardResponse } from "../.tmp-test/dashboard.js";

const script = (await dashboardResponse().text()).match(/<script>\s*([\s\S]*?)<\/script>/)[1];
const between = (start, end) => script.slice(script.indexOf(start), script.indexOf(end, script.indexOf(start)));
const OFFLINE = "Could not reach clocked. Check your connection and try again.";

/** Runs one piece of the page with every request and clipboard write failing. */
function offline(source, extra = {}) {
  const elements = new Map(), requests = [];
  const $ = (id) => {
    if (!elements.has(id)) elements.set(id, { value: "", textContent: "", className: "", disabled: false });
    return elements.get(id);
  };
  const context = {
    $, meEmail: "me@example.test", invitationCallbackURL: () => "/", setTimeout() {}, clearTimeout() {},
    navigator: { clipboard: { writeText: async () => { throw new Error("denied"); } } },
    async api(path) { requests.push(path); throw new TypeError("Failed to fetch"); },
    ...extra,
  };
  runInNewContext(source, context);
  return { $, requests };
}
const failed = ($, id) => {
  assert.equal($(id).textContent, OFFLINE);
  assert.equal($(id).className, "msg err");
};

test("creating a device token offline explains itself and enables the button again", async () => {
  const { $, requests } = offline(between('$("mintToken").onclick =', "let revokeArmedId"));
  $("tokenName").value = "Laptop";
  await $("mintToken").onclick();
  assert.deepEqual(requests, ["/api/tokens"]);
  assert.equal($("mintToken").disabled, false);
  assert.equal($("tokenName").value, "Laptop");
  failed($, "tokenMsg");
});

test("disconnecting a device offline puts the button back", async () => {
  const { $, requests } = offline(between("let revokeArmedId", "const exportBtn"));
  const button = { dataset: { tokenId: "t1" }, disabled: false, textContent: "Disconnect", isConnected: true,
    getAttribute: () => "Disconnect Laptop", setAttribute() {} };
  const event = { target: { closest: () => button } };
  await $("tokenList").onclick(event);
  assert.deepEqual(requests, [], "the first click only arms the button");
  await $("tokenList").onclick(event);
  assert.deepEqual(requests, ["/api/tokens/t1"]);
  assert.equal(button.disabled, false);
  assert.equal(button.textContent, "Disconnect");
  failed($, "tokenMsg");
});

test("exporting offline replaces the progress message", async () => {
  const { $ } = offline(between("const exportBtn", "let deleteArmed"));
  await $("exportData").onclick();
  failed($, "privacyMsg");
});

test("deleting cloud data offline enables the button again", async () => {
  const { $, requests } = offline(between("let deleteArmed", "// ---- recipients ----"));
  await $("deleteData").onclick();
  await $("deleteData").onclick();
  assert.deepEqual(requests, ["/api/account/delete"]);
  assert.equal($("deleteData").disabled, false);
  assert.equal($("deleteData").textContent, "Delete cloud data");
  failed($, "privacyMsg");
});

test("resending a verification email offline says so in both places", async () => {
  const gate = offline(between('if ($("resendVerifyGate"))', "// ---- teams / organizations"));
  await gate.$("resendVerifyGate").onclick();
  failed(gate.$, "verifyGateMsg");
  const banner = offline(between("const resendBtn", '$("copyToken").onclick'));
  await banner.$("resendVerify").onclick();
  failed(banner.$, "tokenMsg");
});

test("a refused clipboard asks for a manual copy of the invitation link", async () => {
  const { $ } = offline(between('$("copyOperatorInvite").onclick', "let inactivityLoadVersion"));
  await $("copyOperatorInvite").onclick();
  assert.equal($("operatorInviteMsg").textContent, "Select the link and copy it manually.");
});

/** Timers that fire only when the test says so. */
function manualTimers() {
  const pending = new Map();
  let last = 0;
  return {
    setTimeout(run) { pending.set(++last, run); return last; },
    clearTimeout(id) { pending.delete(id); },
    fire(id) { const run = pending.get(id); pending.delete(id); run?.(); },
  };
}

test("the timer of a failed disconnect does not cancel the next attempt", async () => {
  const timers = manualTimers();
  const { $, requests } = offline(between("let revokeArmedId", "const exportBtn"), timers);
  let label = "Disconnect Laptop";
  const button = { dataset: { tokenId: "t1" }, disabled: false, textContent: "Disconnect", isConnected: true,
    getAttribute: () => label, setAttribute(_name, value) { label = value; } };
  const click = () => $("tokenList").onclick({ target: { closest: () => button } });
  await click();
  assert.equal(label, "Confirm disconnecting Laptop");
  await click();
  assert.equal(label, "Disconnect Laptop");
  await click();
  timers.fire(1);
  assert.equal(button.textContent, "Confirm");
  await click();
  assert.equal(requests.length, 2);
  await click();
  timers.fire(3);
  assert.equal(button.textContent, "Disconnect", "an attempt nobody confirms still times out");
  assert.equal(label, "Disconnect Laptop");
  await click();
  assert.equal(requests.length, 2);
});

test("arming a second device leaves the first one to time out", async () => {
  const timers = manualTimers();
  const { $, requests } = offline(between("let revokeArmedId", "const exportBtn"), timers);
  const device = (name) => {
    const button = { label: "Disconnect " + name, dataset: { tokenId: name }, textContent: "Disconnect", isConnected: true,
      getAttribute: () => button.label, setAttribute(_name, value) { button.label = value; } };
    return button;
  };
  const laptop = device("Laptop"), desk = device("Desk");
  const click = (button) => $("tokenList").onclick({ target: { closest: () => button } });
  await click(laptop);
  await click(desk);
  timers.fire(1);
  assert.deepEqual([laptop.textContent, laptop.label], ["Disconnect", "Disconnect Laptop"]);
  await click(desk);
  assert.deepEqual(requests, ["/api/tokens/Desk"]);
});

test("the timer of a failed delete does not cancel the next attempt", async () => {
  const timers = manualTimers();
  const { $, requests } = offline(between("let deleteArmed", "// ---- recipients ----"), timers);
  const click = () => $("deleteData").onclick();
  await click();
  await click();
  await click();
  timers.fire(1);
  assert.equal($("deleteData").textContent, "Confirm delete");
  await click();
  assert.equal(requests.length, 2);
  await click();
  timers.fire(3);
  assert.equal($("deleteData").textContent, "Delete cloud data");
});
