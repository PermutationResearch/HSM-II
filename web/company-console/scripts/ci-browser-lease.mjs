// The scratch Agent Chat worker leases a browser even for workspace-only tasks.
// Use a real, offline Chromium context per lease. No hosted provider is involved.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { json } from "node:stream/consumers";
import { chromium } from "playwright";

const selfTest = process.argv[2] === "--self-test";
const key = selfTest ? randomUUID() : process.env.BROWSERBASE_API_KEY;
assert.ok(key, "A per-run browser lease token is required");
const sessions = new Map();

async function handle(browser, req, res) {
  const reply = (status, data) => {
    res.writeHead(status, { "content-type": "application/json" });
    res.end(JSON.stringify(data));
  };
  if (req.headers.authorization !== "Bearer " + key) return reply(401);
  if (req.method === "POST" && req.url === "/v1/sessions") {
    req.resume();
    const context = await browser.newContext({ offline: true, serviceWorkers: "block" });
    try {
      await context.route("**/*", (route) => route.abort());
      const page = await context.newPage();
      const cdp = await context.newCDPSession(page);
      const id = randomUUID();
      sessions.set(id, { context, cdp });
      // The worker uses the HTTP API exclusively. Never expose Chromium's socket.
      return reply(201, { id, ws_url: "" });
    } catch (error) {
      await context.close();
      throw error;
    }
  }

  const match = /^\/v1\/sessions\/([\da-f-]+)(\/cdp)?$/.exec(req.url);
  const session = match && sessions.get(match[1]);
  if (!session) return reply(404);
  if (req.method === "DELETE" && !match[2]) {
    await session.context.close();
    sessions.delete(match[1]);
    return reply(204);
  }
  if (req.method !== "POST" || !match[2]) return reply(405);

  // This gate needs no external sites, browser-wide commands or filesystem access.
  const { method, params } = await json(req);
  if (method === "Page.navigate" && params.url === "about:blank") {
    return reply(200, await session.cdp.send(method, { url: params.url }));
  }
  if (
    method === "Runtime.evaluate" &&
    ["document.readyState", "document.title"].includes(params.expression)
  ) {
    return reply(
      200,
      await session.cdp.send(method, { expression: params.expression, returnByValue: true }),
    );
  }
  if (method === "Page.captureScreenshot") return reply(200, await session.cdp.send(method));
  return reply(403);
}

async function verify(base, browser) {
  const headers = { authorization: "Bearer " + key };
  const create = (authorization) =>
    fetch(base + "/sessions", { method: "POST", headers: { authorization } });
  assert.equal((await create("Bearer rejected")).status, 401);
  assert.equal(browser.contexts().length, 0);
  const result = await create(headers.authorization);
  assert.equal(result.status, 201);
  const { id } = await result.json();
  assert.equal(browser.contexts().length, 1);
  const url = base + "/sessions/" + id;
  const command = (method, params) =>
    fetch(url + "/cdp", { method: "POST", headers, body: JSON.stringify({ method, params }) });
  const state = await command("Runtime.evaluate", { expression: "document.readyState" });
  assert.equal((await state.json()).result.value, "complete");
  assert.equal((await command("Page.navigate", { url: "https://example.invalid" })).status, 403);
  assert.equal((await fetch(url, { method: "DELETE", headers })).status, 204);
  assert.equal(browser.contexts().length, 0);
  assert.equal((await fetch(url, { method: "DELETE", headers })).status, 404);
}

const home = await mkdtemp(join(tmpdir(), "chat-chromium-"));
let browser;
let server;
try {
  browser = await chromium.launch({
    env: { HOME: home, TMPDIR: home, PATH: "/usr/bin:/bin" },
    executablePath: process.env.HSM_CHROME_EXECUTABLE || undefined,
    handleSIGTERM: false,
    handleSIGINT: false,
  });
  server = createServer((req, res) => {
    handle(browser, req, res).catch(() => res.writeHead(500).end());
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const base = "http://127.0.0.1:" + server.address().port + "/v1";
  if (selfTest) {
    await verify(base, browser);
  } else {
    console.log(base);
    const { promise, resolve } = Promise.withResolvers();
    process.once("SIGTERM", resolve);
    process.once("SIGINT", resolve);
    browser.once("disconnected", resolve);
    await promise;
    process.off("SIGTERM", resolve);
    process.off("SIGINT", resolve);
    browser.off("disconnected", resolve);
    assert.ok(browser.isConnected(), "Lease Chromium disconnected");
  }
} finally {
  if (server?.listening) await new Promise((resolve) => server.close(resolve));
  await browser?.close();
  await rm(home, { recursive: true, force: true });
}
