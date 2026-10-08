import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { copyOpenuiRuntime } from "./copy-openui-runtime.mjs";

test("standalone packaging delivers the built shared visual runtime and refuses missing or stale assets", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "openui-package-"));
  try {
    const app = path.join(root, "web/company-console");
    const output = path.join(root, "release");
    const built = path.join(root, "integrations/company-os-openui/dist/renderer.js");
    const publicFile = path.join(app, "public/vendor/openui/renderer.js");
    fs.mkdirSync(path.dirname(built), { recursive: true });
    fs.mkdirSync(path.dirname(publicFile), { recursive: true });
    fs.writeFileSync(built, "trusted built runtime");
    assert.throws(() => copyOpenuiRuntime(app, output), /ENOENT/);
    fs.writeFileSync(publicFile, "stale runtime");
    assert.throws(() => copyOpenuiRuntime(app, output), /stale/);
    fs.writeFileSync(publicFile, fs.readFileSync(built));
    copyOpenuiRuntime(app, output);
    assert.equal(fs.readFileSync(path.join(output, "public/vendor/openui/renderer.js"), "utf8"), "trusted built runtime");
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
});
