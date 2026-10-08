import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { createRequire } from "node:module";
import { copyNextRuntime } from "./copy-next-runtime.mjs";

test("standalone resolves omitted Next runtime modules locally with symlinked build dependencies", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "standalone-next-runtime-"));
  try {
    const app = path.join(root, "app");
    const installed = path.join(root, "external", "next");
    const standalone = path.join(root, "deployment");
    const moduleName = "next/dist/server/app-render/dynamic-access-async-storage.external.js";
    fs.mkdirSync(path.join(app, "node_modules"), { recursive: true });
    fs.writeFileSync(path.join(app, "package.json"), "{}");
    fs.mkdirSync(path.join(installed, "dist/server/app-render"), { recursive: true });
    fs.writeFileSync(path.join(installed, "package.json"), '{"name":"next"}');
    fs.writeFileSync(path.join(installed, "dist/server/app-render/dynamic-access-async-storage.external.js"), "module.exports = 'local runtime';");
    fs.symlinkSync(installed, path.join(app, "node_modules/next"));
    fs.mkdirSync(path.join(standalone, "node_modules/next"), { recursive: true });
    fs.writeFileSync(path.join(standalone, "package.json"), "{}");
    fs.writeFileSync(path.join(standalone, "node_modules/next/package.json"), '{"name":"next"}');
    const deployedRequire = createRequire(path.join(standalone, "server.js"));
    assert.throws(() => deployedRequire(moduleName), { code: "MODULE_NOT_FOUND" });
    copyNextRuntime(app, standalone);
    assert.equal(deployedRequire(moduleName), "local runtime");
    const resolved = fs.realpathSync(deployedRequire.resolve(moduleName));
    assert.ok(resolved.startsWith(`${fs.realpathSync(standalone)}${path.sep}`), resolved);
    fs.rmSync(path.join(root, "external"), { recursive: true });
    assert.equal(deployedRequire(moduleName), "local runtime");
    assert.ok(fs.existsSync(resolved), "deployment must retain runtime after build dependencies disappear");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
