import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "../../../integrations/company-os-openui/node_modules/esbuild/lib/main.js";
import { chromium } from "playwright";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const launch = () => chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHROMIUM_CHANNEL });
test("real Console components stream and recover inside a network-isolated iframe", { timeout: 60000 }, async () => {
  const { outputFiles } = await build({ entryPoints: [path.join(root, "scripts/openui-browser-fixture.tsx")], bundle: true, write: false, format: "iife", jsx: "automatic", define: { "process.env": "{}", "process.env.NODE_ENV": '"production"', "process.env.NEXT_PUBLIC_COMPANY_OPENUI": "undefined" }, alias: { "@": root } });
  const runtime = await readFile(path.join(root, "public/vendor/openui/renderer.js"));
  const server = createServer((request, response) => {
    if (request.url === "/fixture.js") { response.setHeader("content-type", "text/javascript"); response.end(outputFiles[0].contents); }
    else if (request.url === "/vendor/openui/renderer.js") { response.setHeader("content-type", "text/javascript"); response.end(runtime); }
    else { response.setHeader("content-type", "text/html"); response.end('<!doctype html><html><body style="background:#101113"><div id="root"></div><script src="/fixture.js"></script></body></html>'); }
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  let browser;
  try {
    browser = await launch();
    const page = await browser.newPage({ viewport: { width: 800, height: 900 } });
    const errors = [];
    const external = [];
    page.on("pageerror", error => errors.push(error.message));
    page.on("request", request => { if (!request.url().startsWith("http://127.0.0.1:") && !request.url().startsWith("about:")) external.push(request.url()); });
    await page.goto(`http://127.0.0.1:${server.address().port}/openui-fixture`);
    const frame = page.frameLocator('iframe[title="Agent-generated visual"]');
    await frame.getByRole("heading", { name: "Quarterly revenue" }).waitFor();
    assert.equal(await frame.locator("svg").count(), 1);
    assert.equal(await frame.getByText("$120k", { exact: true }).count(), 1);
    await frame.getByText("View chart data").click();
    assert.equal(await frame.getByRole("columnheader", { name: "Value" }).count(), 1);
    await page.getByText("Stream partial", { exact: true }).click();
    await frame.getByText("Streaming", { exact: true }).waitFor();
    await page.getByText("Finish reply", { exact: true }).click();
    await frame.getByRole("heading", { name: "Quarterly revenue" }).waitFor();
    await page.setViewportSize({ width: 390, height: 850 });
    const bounds = await page.locator("iframe").boundingBox();
    assert.ok(bounds.width <= 390 && bounds.height >= 100 && bounds.height <= 4000, JSON.stringify(bounds));
    await page.screenshot({ path: "/private/tmp/company-os-openui-console.png", fullPage: true });
    await page.getByText("Unsupported component", { exact: true }).click();
    await frame.getByText("Visual content is incomplete or contains unsupported components.").waitFor();
    assert.equal(await frame.getByRole("button", { name: "Approve" }).count(), 0);
    const isolation = await page.frames()[1].evaluate(() => {
      let denied = false;
      try { void parent.document.body; } catch { denied = true; }
      return { denied, csp: document.querySelector('meta[http-equiv="Content-Security-Policy"]').content };
    });
    assert.equal(isolation.denied, true);
    assert.match(isolation.csp, /connect-src 'none'/);
    assert.deepEqual(external, []);
    assert.deepEqual(errors, []);
  } finally {
    await browser?.close();
    await new Promise(resolve => server.close(resolve));
  }
});

test("actual Zeron host document renders the same OpenUI fixture in its nested sandbox", { timeout: 30000, skip: !process.env.COMPANY_OS_OPENUI_NATIVE_DOCUMENT }, async () => {
  const document = await readFile(process.env.COMPANY_OS_OPENUI_NATIVE_DOCUMENT, "utf8");
  const browser = await launch();
  try {
    const page = await browser.newPage({ viewport: { width: 800, height: 900 } });
    const errors = [];
    const finishedRequests = [];
    page.on("pageerror", error => errors.push(error.message));
    page.on("requestfinished", request => finishedRequests.push(request.url()));
    await page.setContent(document);
    const frame = page.frameLocator("iframe#visualization");
    await frame.getByRole("heading", { name: "Quarterly revenue" }).waitFor();
    assert.equal(await frame.locator("svg").count(), 1);
    assert.equal(await frame.getByText("$120k", { exact: true }).count(), 1);
    assert.equal(await frame.getByText("</script><script>parent.postMessage", { exact: false }).count(), 1);
    await page.waitForFunction(() => document.title.startsWith("zeron-visual-height:"));
    const height = Number((await page.title()).split(":")[1]);
    assert.ok(height >= 120 && height <= 4000, String(height));
    assert.notEqual(height, 3999, "model source executed instead of rendering as text");
    const denied = await page.frames()[1].evaluate(async () => {
      let host = false, network = false;
      try { void parent.document.body; } catch { host = true; }
      try { await fetch("https://attacker.invalid/pixel"); } catch { network = true; }
      return { host, network };
    });
    assert.deepEqual(denied, { host: true, network: true });
    assert.deepEqual(finishedRequests, []);
    assert.deepEqual(errors, []);
    await page.screenshot({ path: "/private/tmp/company-os-openui-native.png", fullPage: true });
  } finally { await browser.close(); }
});
