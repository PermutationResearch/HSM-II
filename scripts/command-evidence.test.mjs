import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const root = join(import.meta.dirname, "..");
const read = (file) => JSON.parse(readFileSync(file, "utf8"));
const commands = read(join(root, "config/company-os-command-registry.v1.json")).commands;
function entry(name) {
  const command = commands.find((row) => row.path === "scripts/company-os-" + name);
  assert.ok(command, name);
  assert.equal(command.execution, undefined, "inventory evidence cannot enable command dispatch");
  return command;
}

for (const [name, args] of [
  ["native-doctor.mjs", ["--json", "--offline", "--execution-path", "codex"]],
  ["maturity-report.mjs", []],
  ["run-admission-audit.mjs", []],
]) {
  test(name + " emits its registered report schema", () => {
    const command = entry(name);
    const result = spawnSync(process.execPath, [command.path, ...args], {
      cwd: root,
      env: { PATH: process.env.PATH },
      encoding: "utf8",
    });
    assert.equal(result.status, name === "native-doctor.mjs" ? 78 : 0, result.stderr);
    const report = JSON.parse(result.stdout);
    assert.equal(report.schema, command.receipt_schema);
    if (name === "native-doctor.mjs") assert.equal(report.connectivity_checked, false);
  });
}

for (const [name, tools, output, attempts] of [
  ["asupersync-runtime-check.mjs", ["cargo"], "asupersync-runtime-check.json", 1],
  ["cass-memory-check.mjs", ["cm", "cass"], "cass-memory-check.json", 7],
]) {
  test(name + " persists the real child status and never retries a failure", (t) => {
    const command = entry(name);
    const dir = mkdtempSync(join(tmpdir(), "command-outcome-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    mkdirSync(join(dir, "scripts"));
    copyFileSync(join(root, command.path), join(dir, command.path));
    for (const tool of tools) {
      writeFileSync(join(dir, tool), '#!/bin/sh\necho "$@" >> calls\nexit "$RESULT"\n', {
        mode: 0o700,
      });
    }
    for (const status of [1, 0]) {
      writeFileSync(join(dir, "calls"), "");
      const result = spawnSync(process.execPath, [command.path], {
        cwd: dir,
        encoding: "utf8",
        env: { PATH: dir, RESULT: String(status) },
      });
      assert.equal(result.status, status, result.stderr);
      const report = read(join(dir, "runs", output));
      assert.equal(report.schema, command.receipt_schema);
      assert.equal(report.ok, status === 0);
      const calls = readFileSync(join(dir, "calls"), "utf8").trim().split("\n");
      assert.equal(calls.length, attempts);
      assert.equal(new Set(calls).size, attempts);
    }
  });
}
