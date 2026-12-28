import assert from "node:assert/strict";
import { test } from "node:test";
import { dashboardResponse } from "../.tmp-test/dashboard.js";
import {
  DOWNLOAD_URL,
  DOWNLOAD_URL_EXTENSION,
  DOWNLOAD_URL_LINUX,
  DOWNLOAD_URL_MAC,
  DOWNLOAD_URL_WIN,
  downloadExtensionResponse,
  downloadLinuxResponse,
  downloadResponse,
  isDownloadMethod,
} from "../.tmp-test/download.js";

test("download route redirects to the GitHub release installer", () => {
  assert.equal(
    DOWNLOAD_URL,
    "https://github.com/DaveDushi/clocked/releases/latest/download/clocked-setup.exe",
  );

  const response = downloadResponse(null);

  assert.equal(response.status, 302);
  assert.equal(response.headers.get("location"), DOWNLOAD_URL);
  assert.equal(response.headers.get("cache-control"), "no-store");
});

test("download picks the installer for the visitor's desktop and sends devices that cannot run it to the access form", () => {
  const cases = [
    ["Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36", DOWNLOAD_URL_LINUX],
    ["Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0", DOWNLOAD_URL_LINUX],
    ["Mozilla/5.0 (Linux; Android 16; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36", "/#access"],
    ["Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.0 Safari/605.1.15", DOWNLOAD_URL_MAC],
    ["Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148", "/#access"],
    ["Mozilla/5.0 (iPad; CPU OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148", "/#access"],
    ["Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36", "/#access"],
    ["Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36", DOWNLOAD_URL_WIN],
    ["", DOWNLOAD_URL_WIN],
  ];
  for (const [agent, expected] of cases) assert.equal(downloadResponse(agent).headers.get("location"), expected, agent);
});

test("the Linux route always redirects to the stable release archive", () => {
  assert.equal(
    DOWNLOAD_URL_LINUX,
    "https://github.com/DaveDushi/clocked/releases/latest/download/clocked-linux-x86_64-ubuntu-24.04.tar.gz",
  );
  const response = downloadLinuxResponse();
  assert.equal(response.status, 302);
  assert.equal(response.headers.get("location"), DOWNLOAD_URL_LINUX);
  assert.equal(response.headers.get("cache-control"), "no-store");
});

test("extension download redirects to stable chrome zip on latest release", () => {
  assert.equal(
    DOWNLOAD_URL_EXTENSION,
    "https://github.com/DaveDushi/clocked/releases/latest/download/clocked-chrome.zip",
  );
  const response = downloadExtensionResponse();
  assert.equal(response.status, 302);
  assert.equal(response.headers.get("location"), DOWNLOAD_URL_EXTENSION);
});

test("download route accepts browser GETs and HEAD probes", () => {
  assert.equal(isDownloadMethod("GET"), true);
  assert.equal(isDownloadMethod("HEAD"), true);
  assert.equal(isDownloadMethod("POST"), false);
});

test("dashboard advertises every desktop installer and the Chrome extension", async () => {
  const html = await dashboardResponse().text();

  assert.match(html, /href="\/download\/win"/);
  assert.match(html, /Download for Windows/);
  assert.match(html, /href="\/download\/mac"/);
  assert.match(html, /href="\/download\/linux"/);
  assert.match(html, /href="\/download\/extension"/);
  assert.match(html, /Chrome extension/);
});

test("landing page keeps hosted access, self-hosting and the timesheet UI available", async () => {
  const html = await dashboardResponse().text();
  assert.match(html, /id="heroRequestAccess"/);
  assert.match(html, /id="access"/, "the target of /download on a phone");
  assert.match(html, /data-kind="individual"/);
  assert.match(html, /data-kind="team"/);
  assert.match(html, /Can I self-host\?/);
  assert.match(html, /id="dlgDay"/);
});

test("dashboard exposes additive device tokens instead of a revoke-all control", async () => {
  const html = await dashboardResponse().text();
  assert.match(html, /<button id="mintToken"[^>]*>Create token<\/button>/);
  assert.match(html, /id="tokenList"/);
  assert.match(html, /Token created\. Paste it into that device's settings\./);
  assert.doesNotMatch(html, /id="regenToken"/);
});

test("dashboard exposes the complete monthly delivery schedule", async () => {
  const html = await dashboardResponse().text();
  assert.match(html, /id="sendDay"/);
  assert.match(html, /id="sendTime" type="time"/);
  assert.match(html, /id="sendTimezone"/);
  assert.match(html, /Intl\.supportedValuesOf\("timeZone"\)/);
});
