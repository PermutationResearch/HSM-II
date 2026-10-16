import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, copyFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

function runFixture(channel) {
  const fixture = mkdtempSync(join(tmpdir(), "browser-smoke-channel-"));
  try {
    mkdirSync(join(fixture, "scripts"));
    const consoleRoot = join(fixture, "web", "company-console");
    const playwrightRoot = join(consoleRoot, "node_modules", "playwright");
    mkdirSync(playwrightRoot, { recursive: true });
    writeFileSync(join(consoleRoot, "package.json"), '{"type":"module"}');
    writeFileSync(join(playwrightRoot, "package.json"), '{"main":"index.cjs"}');
    writeFileSync(join(playwrightRoot, "index.cjs"), `
      const fs = require("node:fs");
      module.exports.chromium = {
        launch: async (options) => {
          fs.writeFileSync(process.env.FIXTURE_LAUNCH_OPTIONS, JSON.stringify(options));
          return {
            newContext: async () => ({
              newPage: async () => ({
                on() {}, async goto() {}, async waitForTimeout() {},
                async evaluate() { return { viewportWidth: 390, scrollWidth: 390, overflow: 0, offenders: [] }; },
                async close() {},
              }),
            }),
            async close() {},
          };
        },
      };
    `);
    copyFileSync(
      new URL("./company-os-browser-smoke.mjs", import.meta.url),
      join(fixture, "scripts", "company-os-browser-smoke.mjs"),
    );
    const launchPath = join(fixture, "launch.json");
    const env = { ...process.env, FIXTURE_LAUNCH_OPTIONS: launchPath };
    delete env.PLAYWRIGHT_CHROMIUM_CHANNEL;
    if (channel !== undefined) env.PLAYWRIGHT_CHROMIUM_CHANNEL = channel;
    const output = execFileSync(process.execPath, [
      join(fixture, "scripts", "company-os-browser-smoke.mjs"), "--paths", "/fixture",
    ], { env, encoding: "utf8", timeout: 10_000 });
    assert.equal(JSON.parse(output).pass, true, "fixture must complete the public smoke command");
    return JSON.parse(readFileSync(launchPath, "utf8"));
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
}

test("smoke command selects an explicitly configured Chromium channel", () => {
  assert.deepEqual(runFixture("chrome"), { headless: true, channel: "chrome" });
});

test("smoke command retains bundled Chromium when channel is unset", () => {
  assert.deepEqual(runFixture(undefined), { headless: true });
});
