import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtemp, writeFile, mkdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { listAttunements, loadAttunement, matchesTarget } from "./manifest.js";
import { buildBootstrap, wrapAttunementSource } from "./bootstrap.js";
import { assertLoopback } from "./cdp.js";

async function scratch(): Promise<string> {
  return mkdtemp(path.join(tmpdir(), "attune-test-"));
}

test("loads a manifest with its css and js concatenated in order", async () => {
  const dir = path.join(await scratch(), "demo");
  await mkdir(dir, { recursive: true });
  await writeFile(
    path.join(dir, "attunement.json"),
    JSON.stringify({ name: "demo", styles: ["a.css", "b.css"], scripts: ["main.js"] }),
  );
  await writeFile(path.join(dir, "a.css"), "body{}");
  await writeFile(path.join(dir, "b.css"), "div{}");
  await writeFile(path.join(dir, "main.js"), "attune.log('hi')");

  const loaded = await loadAttunement(dir);
  assert.equal(loaded.manifest.name, "demo");
  assert.ok(loaded.css.indexOf("body{}") < loaded.css.indexOf("div{}"));
  assert.match(loaded.js, /attune\.log/);
  assert.equal(loaded.files.length, 4, "manifest plus three assets are watched");
});

// Disabling a third-party app's CSP must be an explicit, per-attunement decision. It also buys
// nothing: Runtime.evaluate is debugger-level and never subject to page CSP, and styles go in
// through adoptedStyleSheets, which applies under CSP.
test("defaults bypassCsp to false and honours an explicit true", async () => {
  const base = await scratch();
  const off = path.join(base, "off");
  const on = path.join(base, "on");
  const explicitlyOff = path.join(base, "explicit-off");
  await mkdir(off, { recursive: true });
  await mkdir(on, { recursive: true });
  await mkdir(explicitlyOff, { recursive: true });
  await writeFile(path.join(off, "attunement.json"), JSON.stringify({ name: "off" }));
  await writeFile(path.join(on, "attunement.json"), JSON.stringify({ name: "on", bypassCsp: true }));
  await writeFile(
    path.join(explicitlyOff, "attunement.json"),
    JSON.stringify({ name: "explicit-off", bypassCsp: false }),
  );
  assert.equal((await loadAttunement(off)).manifest.bypassCsp, false, "omitted must not enable it");
  assert.equal((await loadAttunement(on)).manifest.bypassCsp, true);
  assert.equal((await loadAttunement(explicitlyOff)).manifest.bypassCsp, false);
});

test("the shipped kanban does not disable the host's CSP", async () => {
  const shipped = path.resolve(import.meta.dirname, "..", "attunements", "company-os-kanban");
  assert.equal((await loadAttunement(shipped)).manifest.bypassCsp, false);
});

test("refuses assets that escape the attunement directory", async () => {
  const dir = path.join(await scratch(), "escape");
  await mkdir(dir, { recursive: true });
  await writeFile(
    path.join(dir, "attunement.json"),
    JSON.stringify({ name: "escape", scripts: ["../../../etc/hosts"] }),
  );
  await assert.rejects(() => loadAttunement(dir), /escapes its directory/);
});

test("rejects a manifest without a well-formed name", async () => {
  const dir = path.join(await scratch(), "bad");
  await mkdir(dir, { recursive: true });
  await writeFile(path.join(dir, "attunement.json"), JSON.stringify({ name: "Bad Name!" }));
  await assert.rejects(() => loadAttunement(dir), /lowercase letters/);
});

test("an empty match attaches to every page target", () => {
  assert.equal(matchesTarget({ name: "x" }, { url: "https://anything", title: "t" }), true);
  assert.equal(matchesTarget({ name: "x", match: {} }, { url: "https://anything" }), true);
});

test("a match narrows by url or title substring", () => {
  const manifest = { name: "x", match: { urlIncludes: ["localhost:3050"], titleIncludes: ["Claude"] } };
  assert.equal(matchesTarget(manifest, { url: "http://localhost:3050/tasks" }), true);
  assert.equal(matchesTarget(manifest, { url: "https://example.com", title: "Claude" }), true);
  assert.equal(matchesTarget(manifest, { url: "https://example.com", title: "Other" }), false);
});

test("listAttunements only reports directories that carry a manifest", async () => {
  const root = await scratch();
  await mkdir(path.join(root, "real"), { recursive: true });
  await mkdir(path.join(root, "not-an-attunement"), { recursive: true });
  await writeFile(path.join(root, "real", "attunement.json"), JSON.stringify({ name: "real" }));
  assert.deepEqual(await listAttunements(root), ["real"]);
});

test("the bootstrap is idempotent across re-injection", () => {
  const source = buildBootstrap("__binding");
  assert.match(source, /if \(window\.__attune && window\.__attune\.version === VERSION\) return "reused"/);
});

test("styles are injected as a constructable sheet, not an inline <style> element", () => {
  // Verified against Chromium: under `style-src 'self'` an injected <style> element is created
  // and populated but never applied, and Page.setBypassCSP does not lift CSP on an
  // already-committed document. adoptedStyleSheets is the path that survives a host app's CSP.
  const source = buildBootstrap("__binding");
  assert.match(source, /document\.adoptedStyleSheets = \[\.\.\.document\.adoptedStyleSheets, sheet\]/);
  assert.match(source, /sheet\.replaceSync\(css\)/);
  assert.match(source, /supportsConstructable/, "keeps a fallback for renderers without CSSStyleSheet");
});

test("wrapping disposes the previous instance before applying a new one", () => {
  const wrapped = wrapAttunementSource("demo", "attune.log(1)");
  assert.match(wrapped, /window\.__attune\.register\("demo"\)/);
  assert.match(wrapped, /window\.__attune\.dispose\("demo"\)/);
});

test("the CDP client refuses a non-loopback debugging host", () => {
  assert.doesNotThrow(() => assertLoopback("127.0.0.1"));
  assert.doesNotThrow(() => assertLoopback("localhost"));
  assert.throws(() => assertLoopback("10.0.0.4"), /must stay on loopback/);
});
