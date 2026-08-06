import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { after, before, test } from "node:test";
import { BRIDGE_BINDING_NAME, CompanyOsReadBridge } from "./bridge.js";
import { loadAttunement } from "./manifest.js";
import { OverlayServer, buildOverlayPage } from "./overlay.js";

const COMPANY = "11111111-1111-1111-1111-111111111111";

function stubFetch(body: unknown = { tasks: [] }) {
  return (async () => new Response(JSON.stringify(body), { status: 200 })) as unknown as typeof fetch;
}

function bridge(body?: unknown) {
  return new CompanyOsReadBridge(
    { apiBase: "http://127.0.0.1:3847", bearerToken: "bearer-token", defaultCompanyId: COMPANY },
    stubFetch(body),
  );
}

let directory: string;
let server: OverlayServer;

before(async () => {
  directory = await mkdtemp(path.join(tmpdir(), "attune-overlay-"));
  await writeFile(
    path.join(directory, "attunement.json"),
    JSON.stringify({ name: "overlay-spec", styles: ["style.css"], scripts: ["main.js"] }),
  );
  await writeFile(path.join(directory, "style.css"), ".cos-panel { color: red; }");
  await writeFile(path.join(directory, "main.js"), 'attune.log("mounted");');

  server = new OverlayServer({
    attunementDirectory: directory,
    bridge: bridge({ tasks: [{ id: "t1" }] }),
    watchFiles: false,
    logger: () => {},
    token: "test-token",
  });
  await server.start();
});

after(async () => {
  await server.stop();
  await rm(directory, { recursive: true, force: true });
});

test("the page embeds the runtime, the transport shim and the wrapped attunement", async () => {
  const attunement = await loadAttunement(directory);
  const page = buildOverlayPage(attunement, "/t/test-token", 7);
  assert.ok(page.includes(`window[${JSON.stringify(BRIDGE_BINDING_NAME)}]`), "transport shim missing");
  assert.ok(page.includes("window.__attune"), "bootstrap runtime missing");
  assert.ok(page.includes('setStyle("overlay-spec"'), "stylesheet application missing");
  assert.ok(page.includes('register("overlay-spec")'), "wrapped attunement script missing");
  assert.ok(page.includes(".cos-panel"), "attunement css missing");
  assert.ok(page.includes('dataset.attuneHost = "overlay"'), "overlay host flag missing");
});

test("the overlay page is served under the token path only", async () => {
  const ok = await fetch(server.url);
  assert.equal(ok.status, 200);
  assert.match(await ok.text(), /window\.__attune/);

  const wrongToken = await fetch(server.url.replace("test-token", "other-token"));
  assert.equal(wrongToken.status, 404);
});

test("the bridge endpoint answers allowlisted queries through the shared bridge", async () => {
  const response = await fetch(new URL("bridge", server.url), {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ callId: "c1", query: "tasks", params: { limit: 5 } }),
  });
  assert.equal(response.status, 200);
  const reply = (await response.json()) as { callId: string; ok: boolean; data?: unknown };
  assert.equal(reply.callId, "c1");
  assert.equal(reply.ok, true);
  assert.deepEqual(reply.data, { tasks: [{ id: "t1" }] });
});

test("the bridge endpoint rejects off-allowlist queries with ok:false, not an escape", async () => {
  const response = await fetch(new URL("bridge", server.url), {
    method: "POST",
    body: JSON.stringify({ callId: "c2", query: "tasks_delete" }),
  });
  assert.equal(response.status, 200);
  const reply = (await response.json()) as { ok: boolean; error?: string };
  assert.equal(reply.ok, false);
  assert.match(reply.error ?? "", /unknown query/);
});

test("malformed and oversized bridge payloads are refused", async () => {
  const malformed = await fetch(new URL("bridge", server.url), { method: "POST", body: "{nope" });
  assert.equal(malformed.status, 400);

  const missingFields = await fetch(new URL("bridge", server.url), {
    method: "POST",
    body: JSON.stringify({ query: 42 }),
  });
  assert.equal(missingFields.status, 400);

  const oversized = await fetch(new URL("bridge", server.url), {
    method: "POST",
    body: JSON.stringify({ callId: "c3", query: "tasks", params: { pad: "x".repeat(70 * 1024) } }),
  });
  assert.equal(oversized.status, 413);
});

test("the revision endpoint reports a number the page can poll", async () => {
  const response = await fetch(new URL("rev", server.url));
  assert.equal(response.status, 200);
  const body = (await response.json()) as { rev: number };
  assert.equal(typeof body.rev, "number");
});
