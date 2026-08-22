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

test("the Codex project board uses bounded bridge reads and renders text safely", async () => {
  const directory = path.resolve(import.meta.dirname, "..", "attunements", "codex-thread-kanban");
  const loaded = await loadAttunement(directory);
  assert.equal(loaded.manifest.bypassCsp, false);
  assert.equal(loaded.manifest.requiresCompanyOs, false);
  assert.match(loaded.js, /localStorage\.setItem/);
  assert.match(loaded.js, /textContent = text/);
  assert.doesNotMatch(loaded.js, /\.innerHTML\s*=/);
  assert.match(loaded.js, /attune\.read\("beads_tasks"/);
  assert.match(loaded.js, /attune\.read\("project_files"/);
});

test("the Codex project board dismisses on trusted native navigation and retargets by project id", async () => {
  const directory = path.resolve(import.meta.dirname, "..", "attunements", "codex-thread-kanban");
  const loaded = await loadAttunement(directory);
  assert.match(loaded.js, /event\.isTrusted/);
  assert.match(loaded.js, /data-app-action-sidebar-thread-row/);
  assert.match(loaded.js, /data-app-action-sidebar-project-row/);
  assert.match(loaded.js, /setBoardOpen\(false,\s*"native-/);
  assert.match(loaded.js, /projectId/);
});

test("the Codex board offers in-board project selection and interactive folders", async () => {
  const directory = path.resolve(import.meta.dirname, "..", "attunements", "codex-thread-kanban");
  const loaded = await loadAttunement(directory);
  assert.match(loaded.js, /ctk-project-select/);
  assert.match(loaded.js, /Tasks Manager/);
  assert.match(loaded.js, /handleTasksManagerClick/);
  assert.match(loaded.js, /handleTasksManagerPointerDown/);
  assert.match(loaded.js, /pointerHandledControl/);
  assert.match(loaded.js, /addEventListener\("pointerdown"/);
  assert.match(loaded.js, /stopImmediatePropagation/);
  assert.match(loaded.js, /namedRect\.left > 0/);
  assert.match(loaded.js, /ctk-project-menu/);
  assert.match(loaded.js, /aria-expanded/);
  assert.match(
    loaded.css,
    /\.ctk-viewbar[\s\S]*?-webkit-app-region:\s*no-drag/,
    "real mouse input must opt the top toolbar out of Codex's native window drag region",
  );
  assert.doesNotMatch(loaded.js, /create\("select", "ctk-project-name/);
  assert.match(loaded.js, /syncProjectOptions/);
  assert.match(loaded.js, /data-app-action-sidebar-project-id/);
  assert.doesNotMatch(
    loaded.js,
    /nativeRow[\s\S]{0,160}\.click\(\)/,
    "the in-board picker must not trigger native navigation and dismiss its own board",
  );
  assert.match(loaded.js, /collapsedPaths/);
  assert.match(loaded.js, /entry\.type === "directory"/);
});

test("the Tasks Manager opens a bounded Bead history inspector from a card", async () => {
  const directory = path.resolve(import.meta.dirname, "..", "attunements", "codex-thread-kanban");
  const loaded = await loadAttunement(directory);
  assert.match(loaded.js, /attune\.read\("bead_detail"/);
  assert.match(loaded.js, /ctk-detail-panel/);
  assert.match(loaded.js, /Next before completion/);
  assert.match(loaded.js, /Latest update/);
  assert.match(loaded.js, /Recent history/);
  assert.match(loaded.js, /openBeadDetail/);
  assert.match(loaded.js, /closeBeadDetail/);
  assert.match(loaded.js, /ctk-card\[data-task-id\]/);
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

test("a match can exclude auxiliary renderer URLs before positive matching", () => {
  const manifest = {
    name: "x",
    match: { urlIncludes: ["app://-/index.html"], urlExcludes: ["initialRoute=%2Favatar-overlay"] },
  };
  assert.equal(matchesTarget(manifest, { url: "app://-/index.html" }), true);
  assert.equal(
    matchesTarget(manifest, { url: "app://-/index.html?initialRoute=%2Favatar-overlay" }),
    false,
  );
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
