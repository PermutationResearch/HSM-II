import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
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
    fs.writeFileSync(
      path.join(installed, "dist/server/app-render/dynamic-access-async-storage.external.js"),
      "module.exports = 'local runtime';",
    );
    fs.symlinkSync(installed, path.join(app, "node_modules/next"));
    fs.mkdirSync(path.join(standalone, "node_modules/next"), { recursive: true });
    fs.writeFileSync(path.join(standalone, "package.json"), "{}");
    fs.writeFileSync(path.join(standalone, "node_modules/next/package.json"), '{"name":"next"}');
    const deployedRequire = createRequire(path.join(standalone, "server.js"));
    // Model a fresh deployment without the test runner's NODE_PATH or module cache.
    const probe = (assertion) =>
      execFileSync(
        process.execPath,
        [
          "--no-global-search-paths",
          "-e",
          `const assert = require("node:assert/strict"); const load = () => require(process.argv[1]); ${assertion}`,
          moduleName,
        ],
        { cwd: standalone },
      );
    probe('assert.throws(load, { code: "MODULE_NOT_FOUND" })');
    copyNextRuntime(app, standalone);
    assert.equal(deployedRequire(moduleName), "local runtime");
    const resolved = fs.realpathSync(deployedRequire.resolve(moduleName));
    assert.ok(resolved.startsWith(`${fs.realpathSync(standalone)}${path.sep}`), resolved);
    fs.rmSync(path.join(root, "external"), { recursive: true });
    assert.equal(deployedRequire(moduleName), "local runtime");
    assert.ok(
      fs.existsSync(resolved),
      "deployment must retain runtime after build dependencies disappear",
    );
    probe('assert.equal(load(), "local runtime")');
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("standalone retains Next's transitive runtime dependencies after build dependencies disappear", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "standalone-next-dependencies-"));
  try {
    const app = path.join(root, "app");
    const installed = path.join(app, "node_modules");
    const standalone = path.join(root, "deployment");
    fs.mkdirSync(path.join(installed, "next"), { recursive: true });
    fs.mkdirSync(path.join(installed, "helper"), { recursive: true });
    fs.mkdirSync(path.join(installed, "leaf"), { recursive: true });
    fs.writeFileSync(path.join(app, "package.json"), "{}");
    fs.mkdirSync(path.join(installed, "app-runtime"), { recursive: true });
    fs.writeFileSync(
      path.join(app, "package.json"),
      JSON.stringify({ dependencies: { next: "1", helper: "1", "app-runtime": "1" } }),
    );
    fs.writeFileSync(path.join(installed, "app-runtime/package.json"), '{"name":"app-runtime"}');
    fs.writeFileSync(
      path.join(installed, "app-runtime/index.js"),
      "module.exports = 'retained app runtime';",
    );
    fs.writeFileSync(
      path.join(installed, "next/package.json"),
      JSON.stringify({ name: "next", dependencies: { helper: "1" } }),
    );
    fs.writeFileSync(path.join(installed, "next/index.js"), "module.exports = require('helper');");
    fs.writeFileSync(
      path.join(installed, "helper/package.json"),
      JSON.stringify({
        name: "helper",
        exports: { ".": "./index.js" },
        peerDependencies: { leaf: "1" },
      }),
    );
    fs.writeFileSync(path.join(installed, "helper/index.js"), "module.exports = require('leaf');");
    fs.writeFileSync(path.join(installed, "leaf/package.json"), '{"name":"leaf"}');
    fs.writeFileSync(path.join(installed, "leaf/index.js"), "module.exports = 'retained leaf';");
    copyNextRuntime(app, standalone);
    fs.rmSync(app, { recursive: true });
    const deployedRequire = createRequire(path.join(standalone, "server.js"));
    assert.equal(deployedRequire("next"), "retained leaf");
    assert.equal(deployedRequire("app-runtime"), "retained app runtime");
    assert.equal(
      fs.realpathSync(path.join(standalone, "node_modules/next/node_modules/helper")),
      fs.realpathSync(path.join(standalone, "node_modules/helper")),
      "owner references must share the canonical installed package instance",
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("missing required runtime dependencies fail packaging", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "standalone-next-missing-"));
  try {
    const app = path.join(root, "app");
    fs.mkdirSync(path.join(app, "node_modules/next"), { recursive: true });
    fs.writeFileSync(path.join(app, "package.json"), "{}");
    fs.writeFileSync(
      path.join(app, "node_modules/next/package.json"),
      JSON.stringify({ name: "next", dependencies: { "missing-runtime-fixture": "1" } }),
    );
    assert.throws(() => copyNextRuntime(app, path.join(root, "deployment")), {
      code: "MODULE_NOT_FOUND",
    });
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("packaging detaches a traced node_modules alias without changing installed dependencies", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "standalone-next-alias-"));
  try {
    const app = path.join(root, "app");
    const standalone = path.join(root, "deployment");
    const installed = path.join(app, "node_modules");
    fs.mkdirSync(path.join(installed, "next"), { recursive: true });
    fs.mkdirSync(standalone);
    fs.writeFileSync(path.join(app, "package.json"), "{}");
    fs.writeFileSync(path.join(installed, "next/package.json"), '{"name":"next"}');
    fs.writeFileSync(path.join(installed, "next/index.js"), "module.exports = 'preserved';");
    fs.symlinkSync(installed, path.join(standalone, "node_modules"));
    copyNextRuntime(app, standalone);
    assert.equal(
      fs.readFileSync(path.join(installed, "next/index.js"), "utf8"),
      "module.exports = 'preserved';",
    );
    assert.equal(fs.lstatSync(path.join(standalone, "node_modules")).isSymbolicLink(), false);
    fs.rmSync(app, { recursive: true });
    assert.equal(createRequire(path.join(standalone, "server.js"))("next"), "preserved");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("packaging refuses to overwrite its installed source", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "standalone-next-overlap-"));
  try {
    fs.mkdirSync(path.join(root, "node_modules/next"), { recursive: true });
    fs.writeFileSync(path.join(root, "package.json"), "{}");
    fs.writeFileSync(path.join(root, "node_modules/next/package.json"), '{"name":"next"}');
    assert.throws(() => copyNextRuntime(root, root), /overlaps/);
    assert.ok(fs.existsSync(path.join(root, "node_modules/next/package.json")));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("packaging refuses a deployment inside its installed runtime before creating it", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "standalone-next-inside-source-"));
  try {
    const installed = path.join(root, "node_modules/next");
    fs.mkdirSync(installed, { recursive: true });
    fs.writeFileSync(path.join(root, "package.json"), "{}");
    fs.writeFileSync(path.join(installed, "package.json"), '{"name":"next"}');
    const deployment = path.join(installed, "deployment");
    assert.throws(() => copyNextRuntime(root, deployment), /overlaps/);
    assert.equal(fs.existsSync(deployment), false);
    assert.equal(fs.readFileSync(path.join(installed, "package.json"), "utf8"), '{"name":"next"}');
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("packaging rejects overlap with another installed application dependency", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "standalone-app-dependency-overlap-"));
  try {
    const app = path.join(root, "app");
    const externalNext = path.join(root, "external-next");
    fs.mkdirSync(path.join(app, "node_modules/helper"), { recursive: true });
    fs.mkdirSync(externalNext);
    fs.writeFileSync(
      path.join(app, "package.json"),
      JSON.stringify({ dependencies: { next: "1", helper: "1" } }),
    );
    fs.writeFileSync(path.join(externalNext, "package.json"), '{"name":"next"}');
    fs.symlinkSync(externalNext, path.join(app, "node_modules/next"));
    const marker = path.join(app, "node_modules/helper/package.json");
    fs.writeFileSync(marker, '{"name":"helper"}');
    assert.throws(() => copyNextRuntime(app, app), /overlap/);
    const nested = path.join(app, "node_modules/helper/deployment");
    assert.throws(() => copyNextRuntime(app, nested), /overlap/);
    assert.equal(fs.existsSync(nested), false);
    assert.equal(fs.readFileSync(marker, "utf8"), '{"name":"helper"}');
    assert.equal(fs.lstatSync(path.join(app, "node_modules/next")).isSymbolicLink(), true);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
