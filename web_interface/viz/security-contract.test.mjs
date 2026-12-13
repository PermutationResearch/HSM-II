import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const htmlPath = path.join(here, "index.html");
const serverPath = path.join(here, "../../src/main.rs");
const launcherPath = path.join(here, "../../agent_tools/scripts/macos/open-viz.command");

async function text(file) {
  return readFile(file, "utf8");
}

test("the legacy Studio is an inert retirement page", async () => {
  const html = await text(htmlPath);
  assert.match(html, /Studio has been retired/i);
  assert.match(html, /Company Console is the canonical interface/i);
  assert.match(html, /127\.0\.0\.1:3050\/workspace\/dashboard/);
  assert.doesNotMatch(html, /<script\b/i);
  assert.doesNotMatch(html, /\son[a-z]+\s*=/i);
  assert.doesNotMatch(html, /<form\b|<button\b|<input\b|<textarea\b/i);
  assert.doesNotMatch(html, /data-tab=|\/api\/|WebSocket|hyper_graph\.json/i);
});

test("the retirement page denies executable and network content", async () => {
  const html = await text(htmlPath);
  const policy = html.match(/http-equiv="Content-Security-Policy"\s+content="([^"]+)"/i)?.[1] ?? "";
  assert.match(policy, /default-src 'none'/);
  assert.match(policy, /connect-src 'none'/);
  assert.match(policy, /object-src 'none'/);
  assert.match(policy, /form-action 'none'/);
  assert.match(policy, /frame-ancestors 'none'/);
  assert.doesNotMatch(policy, /unsafe-inline|unsafe-eval|https?:/);
});

test("the old diagnostics binary stays retired and its landing page forbids scripts", async () => {
  await assert.rejects(text(serverPath), { code: "ENOENT" });
  const html = await text(htmlPath);
  const csp = html.match(/http-equiv="Content-Security-Policy"\s+content="([^"]+)"/i)?.[1] ?? "";
  assert.match(csp, /(?:^|;\s*)script-src 'none'(?:;|$)/);
  assert.doesNotMatch(csp, /script-src[^;]*(?:'unsafe-inline'|'unsafe-eval'|https?:)/);
  assert.match(csp, /object-src 'none'/);
  assert.match(csp, /base-uri 'none'/);
  assert.match(csp, /frame-ancestors 'none'/);
});

test("retired raw SQL is not advertised by the retirement page", async () => {
  const html = await text(htmlPath);
  assert.doesNotMatch(html, /data-tab=(['"])sql\1|\/query\b|runSql\s*\(/i);
});

test("the legacy launcher redirects only to the canonical Console", async () => {
  const launcher = await text(launcherPath);
  assert.match(launcher, /HSM_COMPANY_CONSOLE_URL/);
  assert.match(launcher, /\/workspace\/graph/);
  assert.doesNotMatch(launcher, /cargo\s+run|--bin\s+hypergraphd|8787|9000|HSM_ROODB/i);
});
