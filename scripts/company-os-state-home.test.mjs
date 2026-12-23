#!/usr/bin/env node
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { copyFile, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import test from "node:test";
import { fileURLToPath } from "node:url";

const sourceRoot = path.dirname(path.dirname(fileURLToPath(import.meta.url)));

async function launch({ state, fallback = false, reject = false }) {
  const fixture = await mkdtemp(path.join(os.tmpdir(), "company-os-state-home-"));
  const root = path.join(fixture, "code root");
  const stateHome = path.join(fixture, "existing API state");
  const bin = path.join(fixture, "bin");
  const capture = path.join(fixture, "argv.jsonl");
  for (const dir of [
    path.join(root, "scripts/meta-harness"),
    path.join(root, "web/company-console/node_modules"),
    path.join(root, "target/debug"),
    stateHome,
    bin,
  ]) {
    await mkdir(dir, { recursive: true });
  }
  for (const name of [
    "company-os-up.sh",
    "company-os-local-auth.sh",
    "company-os-operator-auth.sh",
    "company-os-cache-model-preset.sh",
  ]) {
    const source =
      name === "company-os-up.sh" && process.env.COMPANY_OS_TEST_UP_SOURCE
        ? process.env.COMPANY_OS_TEST_UP_SOURCE
        : path.join(sourceRoot, "scripts", name);
    await copyFile(source, path.join(root, "scripts", name));
  }
  await copyFile(
    path.join(sourceRoot, "scripts/meta-harness/ensure_venv.sh"),
    path.join(root, "scripts/meta-harness/ensure_venv.sh"),
  );
  await writeFile(path.join(bin, "python3"), "#!/bin/bash\nexit 0\n", { mode: 0o755 });
  await symlink(stateHome, path.join(fixture, "state-link"));
  const values = {
    valid: stateHome,
    relative: "relative-state",
    missing: path.join(fixture, "missing"),
    symlink: path.join(fixture, "state-link"),
    unowned: "/usr/bin",
    empty: "",
  };
  await writeFile(path.join(bin, "curl"), '#!/bin/bash\n[[ -f "$FIXTURE_CAPTURE" ]]\n', {
    mode: 0o755,
  });
  await writeFile(path.join(bin, "nc"), '#!/bin/bash\n[[ "${@: -1}" == "59991" ]]\n', {
    mode: 0o755,
  });
  await writeFile(path.join(bin, "srt"), "#!/bin/bash\nexit 0\n", { mode: 0o755 });
  await writeFile(
    path.join(root, "target/debug/hsm_console"),
    `#!${process.execPath}
const fs = require('node:fs');
fs.appendFileSync(process.env.FIXTURE_CAPTURE, JSON.stringify({ argv: process.argv.slice(2), codeRoot: process.env.HSMII_HOME, srt: process.env.HSM_SRT }) + '\\n');
if (process.env.HSM_SRT === '1') process.exit(1);
process.on('SIGTERM', () => process.exit(0));
setInterval(() => {}, 1000);
`,
    { mode: 0o755 },
  );
  const env = {
    PATH: `${bin}:${path.dirname(process.execPath)}:/usr/bin:/bin:/usr/sbin:/sbin`,
    HOME: fixture,
    TMPDIR: fixture,
    HSMII_HOME: root,
    FIXTURE_CAPTURE: capture,
    HSM_COMPANY_OS_IGNORE_ENV_FILES: "1",
    HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH: "1",
    HSM_COMPANY_OS_AUTH_HOME: path.join(fixture, "auth"),
    HSM_COMPANY_OS_DATABASE_URL: "postgres://fixture@127.0.0.1:59991/fixture",
    HSM_COMPANY_OS_LAUNCH_PHASE_FILE: path.join(fixture, "phase"),
    HSM_COMPANY_OS_SKIP_DOCKER: "1",
    HSM_COMPANY_OS_SKIP_BUILD: "1",
    HSM_COMPANY_OS_SKIP_NEXT: "1",
    HSM_COMPANY_OS_ALLOW_DEGRADED: "1",
    HSM_AGENT_CHAT_PROVIDER: "openrouter",
    HSM_EXECUTION_BACKEND: "native",
    HSM_BEADS_PROJECTION_SYNC: "0",
    HSM_BEADS_OUTBOX_WORKER: "0",
    HSM_BEADS_DRIFT_GATE: "0",
    HSM_CONSOLE_PORT: "29991",
    HSM_CONSOLE_STARTUP_RETRIES: fallback ? "2" : "1",
    HSM_CONSOLE_STARTUP_RETRY_DELAY_SECS: "1",
    HSM_SRT: fallback ? "1" : "0",
    HSM_TOOL_SANDBOX: fallback ? "srt" : "docker",
  };
  if (state !== undefined) env.HSM_COMPANY_OS_STATE_HOME = values[state];
  const child = spawn("/bin/bash", [path.join(root, "scripts/company-os-up.sh")], { env });
  let output = "";
  child.stdout.on("data", (chunk) => {
    output += chunk;
  });
  child.stderr.on("data", (chunk) => {
    output += chunk;
  });
  const completion = once(child, "close");
  let joined = false;
  try {
    const deadline = Date.now() + 10_000;
    while (
      child.exitCode === null &&
      !output.includes("supervising Company OS API") &&
      Date.now() < deadline
    )
      await delay(20);
    assert.ok(Date.now() < deadline, `launcher did not complete startup:\n${output}`);
    if (reject) {
      assert.notEqual(child.exitCode, null, `invalid state home started the API:\n${output}`);
      const [code] = await completion;
      joined = true;
      assert.notEqual(code, 0, output);
      assert.match(
        output,
        /HSM_COMPANY_OS_STATE_HOME.*absolute.*owned.*existing.*directory/,
        output,
      );
      await assert.rejects(readFile(capture), { code: "ENOENT" });
      await assert.rejects(readFile(path.join(fixture, "phase")), { code: "ENOENT" });
      return;
    }
    assert.equal(child.exitCode, null, output);
    assert.match(output, /supervising Company OS API/, output);
    const launches = (await readFile(capture, "utf8"))
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line));
    assert.equal(launches.length, fallback ? 2 : 1, output);
    for (const run of launches) {
      assert.deepEqual(
        run.argv,
        state === undefined ? ["--port", "29991"] : ["--port", "29991", "--config", stateHome],
      );
      assert.equal(run.codeRoot, root, "state selection must preserve the tested code root");
    }
    if (fallback)
      assert.deepEqual(
        launches.map((run) => run.srt),
        ["1", "0"],
      );
  } finally {
    if (!joined) {
      if (child.exitCode === null) child.kill("SIGTERM");
      await completion;
    }
    await rm(fixture, { recursive: true, force: true });
  }
}

test("explicit existing API state home reaches the console without changing code root", () =>
  launch({ state: "valid" }));
test("sandbox retry keeps the same explicit API state home", () =>
  launch({ state: "valid", fallback: true }));
test("unset state home preserves the console's existing argument contract", () => launch({}));
for (const state of ["relative", "missing", "symlink", "unowned", "empty"]) {
  test(`reject ${state} state home before starting the API or reporting startup`, () =>
    launch({ state, reject: true }));
}
