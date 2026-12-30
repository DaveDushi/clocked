import { generateKeyPairSync } from "node:crypto";
import { createServer } from "node:http";

/** Collects background work so a test can wait for it. */
export function background() {
  const work = [];
  return {
    waitUntil(promise) { work.push(promise); },
    async settle() { while (work.length) await Promise.all(work.splice(0)); },
  };
}

/** Records what each account's object was asked to do. `push` and `wake` can stand in for the real senders. */
export function fakeLive(push = async () => {}, wake = async () => {}) {
  const calls = [];
  const get = (user) => ({
    notify: async (what, except) => { calls.push({ user, what, ...(except && { except }) }); },
    push: async (id, except, urgent) => { calls.push({ user: id, push: { except, urgent } }); return push(id, except, urgent); },
    wake: async (id, except) => { calls.push({ user: id, wake: { except } }); return wake(id, except); },
    close: async (device) => { calls.push({ user, close: device }); },
    fetch: async (_url, init) => { calls.push({ user, connect: init.headers }); return new Response("connected"); },
  });
  return { calls, take: () => calls.splice(0), LIVE: { idFromName: (name) => name, get } };
}

/** A local stand-in for Apple. `respond` may delay or return { status, reason }. */
export async function fakeApns(t, respond = () => ({})) {
  const pushes = [];
  const server = createServer(async (req, res) => {
    let body = "";
    for await (const chunk of req) body += chunk;
    const push = { path: req.url, headers: req.headers, body: JSON.parse(body) };
    pushes.push(push);
    const { status = 200, reason } = await respond(push) ?? {};
    res.writeHead(status, { "content-type": "application/json" }).end(reason ? JSON.stringify({ reason }) : "");
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  return {
    pushes, publicKey,
    env: { APNS_KEY: privateKey.export({ type: "pkcs8", format: "pem" }), APNS_KEY_ID: "KEY1234567",
      APNS_TEAM_ID: "TEAM123456", APNS_HOST: `http://127.0.0.1:${server.address().port}` },
  };
}
