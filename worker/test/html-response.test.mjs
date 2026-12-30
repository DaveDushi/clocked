import assert from "node:assert/strict";
import { test } from "node:test";
import { runnerImport } from "vite";
import { dashboardResponse } from "../.tmp-test/dashboard.js";
import { withSecurityHeaders } from "../.tmp-test/security.js";
import { yearPageResponse } from "../.tmp-test/year-page.js";

const { module: { default: worker } } = await runnerImport("./src/index.ts", { configFile: false });

for (const [path, respond] of [["/", dashboardResponse], ["/year", yearPageResponse]]) {
  const url = "https://clocked.test" + path;
  const request = (tag) => new Request(url, { headers: tag === undefined ? {} : { "if-none-match": tag } });

  test(`${path} answers a repeat visit with 304 and the same headers`, async () => {
    const first = respond();
    assert.equal(first.status, 200);
    assert.equal(first.headers.get("cache-control"), "no-cache");
    assert.match(await first.text(), /<\/html>$/);
    const etag = first.headers.get("etag");
    assert.match(etag, /^W\/"[0-9a-f]+-[0-9a-f]+"$/);

    const full = withSecurityHeaders(respond(request()), request());
    for (const tag of [etag, etag.slice(2), `"other", ${etag}`]) {
      const repeat = withSecurityHeaders(respond(request(tag)), request(tag));
      assert.equal(repeat.status, 304, tag);
      assert.equal(await repeat.text(), "");
      assert.match(repeat.headers.get("content-security-policy"), /script-src/);
      assert.deepEqual([...repeat.headers], [...full.headers]);
    }
    for (const tag of ['W/"other"', "", etag.slice(0, -1)]) assert.equal(respond(request(tag)).status, 200, tag);
  });

  test(`${path} passes the validator through the fetch handler`, async () => {
    const env = {};
    const full = await worker.fetch(request(), env);
    assert.equal(full.status, 200);
    const repeat = await worker.fetch(request(full.headers.get("etag")), env);
    assert.equal(repeat.status, 304);
    assert.deepEqual([...repeat.headers], [...full.headers]);
  });
}

test("the two pages have different validators", () => {
  assert.notEqual(dashboardResponse().headers.get("etag"), yearPageResponse().headers.get("etag"));
});
