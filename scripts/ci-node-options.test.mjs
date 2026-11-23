import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

test("the console script chain preserves inherited CI options in every Node child", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "ci-console-node-options-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  copyFileSync(
    fileURLToPath(new URL("../web/company-console/package.json", import.meta.url)),
    join(directory, "package.json"),
  );
  const bin = join(directory, "bin");
  mkdirSync(bin);
  const log = join(directory, "node-calls.log");
  // The real Bun script chain runs; only the external Node executable is a
  // fixture. These calls prove environment propagation, not application tests.
  writeFileSync(
    join(bin, "node"),
    '#!/bin/bash\nprintf "%s\\0%s\\0" "${NODE_OPTIONS:-}" "$*" >> "$CI_NODE_OPTIONS_LOG"\n',
    { mode: 0o755 },
  );
  const reporter = join(directory, "strict-reporter.mjs");
  writeFileSync(reporter, "export default async function* (events) { yield* events; }\n");
  const inherited = [`--test-reporter=${reporter}`, "--test-randomize"];
  const child = spawnSync(process.env.HSM_CI_BUN ?? "bun", ["run", "test"], {
    cwd: directory,
    env: {
      ...process.env,
      PATH: `${bin}:${process.env.PATH ?? ""}`,
      NODE_OPTIONS: inherited.join(" "),
      CI_NODE_OPTIONS_LOG: log,
    },
    encoding: "utf8",
  });
  assert.ifError(child.error);
  assert.equal(child.status, 0, child.stdout + child.stderr);
  const fields = readFileSync(log, "utf8").split("\0");
  fields.pop();
  assert.equal(fields.length % 2, 0, "every child must record its options and arguments");
  const calls = [];
  for (let index = 0; index < fields.length; index += 2) {
    calls.push({ options: fields[index], args: fields[index + 1] });
  }
  assert.ok(calls.length > 0, "the actual package script must invoke Node");
  for (const call of calls) {
    for (const option of inherited) {
      assert.ok(call.options.includes(option), `${call.args} lost inherited ${option}`);
    }
  }
  for (const entrypoint of [
    "partner-workspace-contract.test.mjs",
    "copy-next-runtime.test.mjs",
    "agent-chat-provider.test.mjs",
    "agent-setup-prompt.test.mjs",
    "mcp-registry-trust.test.mjs",
  ]) {
    const call = calls.find((candidate) => candidate.args.includes(entrypoint));
    assert.ok(call, `the pretest/nested test chain must reach ${entrypoint}`);
    if (entrypoint.startsWith("agent-") || entrypoint.startsWith("mcp-")) {
      assert.ok(
        call.options.includes("--import ./scripts/register-tsconfig-paths.mjs"),
        `${entrypoint} must retain its package-specific import`,
      );
    }
  }
});
