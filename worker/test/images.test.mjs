import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runnerImport } from "vite";

const { module: { default: worker } } = await runnerImport("./src/index.ts", { configFile: false });

for (const [source, type, paths] of [
  ["og.ts", "image/jpeg", ["/og.jpg", "/og.png"]],
  ["favicon.ts", "image/png", ["/favicon.ico", "/favicon.png"]],
]) {
  test(`${source} answers with the same image every time and decodes it once`, async (t) => {
    const [, base64] = /_B64\s*=\s*"([^"]+)"/.exec(readFileSync(new URL("../src/" + source, import.meta.url), "utf8"));
    const image = Buffer.from(base64, "base64");
    const decodes = t.mock.method(globalThis, "atob");
    for (const path of [...paths, ...paths]) {
      const response = await worker.fetch(new Request("https://clocked.test" + path), {});
      assert.equal(response.status, 200);
      assert.deepEqual(Object.fromEntries(response.headers), {
        "content-type": type,
        "cache-control": "public, max-age=86400",
        "content-security-policy": "default-src 'none'; frame-ancestors 'none'",
        "cross-origin-opener-policy": "same-origin",
        "permissions-policy": "camera=(), microphone=(), geolocation=()",
        "referrer-policy": "strict-origin-when-cross-origin",
        "strict-transport-security": "max-age=31536000; includeSubDomains",
        "x-content-type-options": "nosniff",
        "x-frame-options": "DENY",
      });
      const bytes = new Uint8Array(await response.arrayBuffer());
      assert.ok(image.equals(bytes), path);
      bytes.fill(0);
    }
    assert.equal(decodes.mock.callCount(), 1);
  });
}

for (const script of ["gen_amber_favicon.py", "gen_favicon.py"]) {
  test(`assets/${script} writes a favicon.ts that decodes once`, () => {
    const generator = readFileSync(new URL("../../assets/" + script, import.meta.url), "utf8");
    assert.match(generator, /image \?\?= decode\(\)/);
    assert.doesNotMatch(generator, /return new Response\(bytes,/);
  });
}
