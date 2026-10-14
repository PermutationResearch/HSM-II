import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";

const source = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
test("web build preserves independent desktop assets; only explicit desktop mode publishes or checks them", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "openui-build-"));
  try {
    const integration = path.join(root, "integrations/company-os-openui");
    fs.mkdirSync(integration, { recursive: true });
    for (const name of ["build.mjs", "catalog.mjs", "schemas.mjs", "library.mjs", "renderer.mjs", "validate.mjs", "compiler.mjs", "forms.mjs", "form-values.mjs", "pricing.mjs", "interactive-formula.mjs", "interactive-route.mjs", "interactive-spatial.mjs", "pipeline.mjs", "pipeline-layout.mjs", "memory-tree.mjs", "chart.mjs", "figure.mjs", "figure-layout.mjs", "server-entry.mjs"]) fs.copyFileSync(path.join(source, name), path.join(integration, name));
    fs.symlinkSync(path.join(source, "node_modules"), path.join(integration, "node_modules"), "dir");
    const consoleRoot = path.join(root, "web/company-console");
    fs.mkdirSync(path.join(consoleRoot, "app/lib"), { recursive: true });
    for (const name of ["openui-server.ts", "openui-surface-storage.ts", "json-value.ts", "company-surface.ts", "company-api-url.ts"]) fs.copyFileSync(path.resolve(source, "../../web/company-console/app/lib", name), path.join(consoleRoot, "app/lib", name));
    fs.copyFileSync(path.resolve(source, "../../web/company-console/tsconfig.json"), path.join(consoleRoot, "tsconfig.json"));
    const desktop = path.join(root, "external/company-os-desktop");
    const nativeRenderer = path.join(desktop, "crates/ui/assets/openui/renderer.js");
    const nativePrompt = path.join(desktop, "crates/engine/assets/openui/prompt.txt");
    const run = (...args) => spawnSync(process.execPath, [path.join(integration, "build.mjs"), ...args], { encoding: "utf8" });
    fs.mkdirSync(path.dirname(nativeRenderer), { recursive: true });
    fs.mkdirSync(path.dirname(nativePrompt), { recursive: true });
    fs.writeFileSync(path.join(desktop, "Cargo.toml"), "[workspace]\n");
    fs.writeFileSync(nativeRenderer, "desktop-owned runtime");
    fs.writeFileSync(nativePrompt, "desktop-owned prompt");
    const built = run();
    assert.equal(built.status, 0, built.stderr);
    assert.equal(fs.readFileSync(nativeRenderer).equals(Buffer.from("desktop-owned runtime")), true, "web build overwrote independent desktop runtime");
    assert.equal(fs.readFileSync(nativePrompt, "utf8"), "desktop-owned prompt");
    assert.equal(run("--check").status, 0, "web-only check must not validate independent desktop artifacts");
    assert.notEqual(run("--desktop", "--check").status, 0, "explicit desktop check detects its stale assets");
    const webRuntime = path.join(integration, "dist/renderer.js");
    const webMtime = fs.statSync(webRuntime, { bigint: true }).mtimeNs;
    const published = run("--desktop");
    assert.equal(published.status, 0, published.stderr);
    assert.equal(fs.statSync(webRuntime, { bigint: true }).mtimeNs, webMtime, "desktop publication must not rewrite web artifacts");
    assert.deepEqual(fs.readFileSync(nativeRenderer), fs.readFileSync(path.join(integration, "dist/renderer.js")));
    assert.deepEqual(fs.readFileSync(nativePrompt), fs.readFileSync(path.join(integration, "dist/native-prompt.txt")));
    assert.equal(run("--desktop", "--check").status, 0);
    fs.unlinkSync(path.join(desktop, "Cargo.toml"));
    assert.notEqual(run("--desktop").status, 0, "explicit desktop publication requires a real desktop checkout");
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
});
