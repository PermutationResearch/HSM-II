import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import test from "node:test";

const SCRIPT = join(resolve(import.meta.dirname, ".."), "scripts", "rust-complexity-signal.mjs");
// Never matches a real process, so a build elsewhere on the machine cannot skip the scan.
const NO_BUSY_BUILD = "rust-complexity-signal-test-no-such-process-9f3c";

// Stands in for `cargo clippy`: like cargo-clippy, the wrapper starts the real
// build as a child and dies alone on SIGTERM, which orphans that child unless
// the whole process group is stopped.
function fixture(t) {
  const directory = mkdtempSync(join(tmpdir(), "rust-complexity-signal-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const wrapper = join(directory, "fake-cargo.sh");
  const buildPidFile = join(directory, "build.pid");
  const startedFile = join(directory, "started");
  writeFileSync(
    wrapper,
    `#!/bin/sh
: > "${startedFile}"
sh -c 'echo $$ > "${buildPidFile}"; exec sleep 300' &
wait
`,
  );
  chmodSync(wrapper, 0o755);
  const env = {
    ...process.env,
    HSM_RUST_COMPLEXITY_CARGO_WRAPPER: wrapper,
    HSM_RUST_COMPLEXITY_BUSY_PATTERN: NO_BUSY_BUILD,
    HSM_RUST_COMPLEXITY_MIN_FREE_KIB: "0",
    HSM_CARGO_TARGET_DIR: join(directory, "target"),
  };
  return { buildPidFile, startedFile, env };
}

function processAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === "EPERM";
  }
}

async function waitFor(predicate, timeoutMilliseconds, message) {
  const deadline = Date.now() + timeoutMilliseconds;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await sleep(50);
  }
  assert.fail(message);
}

function readBuildPid(buildPidFile) {
  return Number(readFileSync(buildPidFile, "utf8").trim());
}

function runSignal(env) {
  return spawnSync(process.execPath, [SCRIPT, "--files", "src/lib.rs"], { encoding: "utf8", env });
}

test("a scan that outlives its budget leaves no build process behind", async (t) => {
  const { buildPidFile, env } = fixture(t);
  const result = runSignal({ ...env, HSM_RUST_COMPLEXITY_BUDGET_MS: "1000" });

  assert.equal(result.status, 0, `the advisory hook must never block a commit:\n${result.stderr}`);
  assert.match(result.stderr, /Stopped Clippy because the advisory time budget expired/u, result.stderr);
  const buildPid = readBuildPid(buildPidFile);
  t.after(() => processAlive(buildPid) && process.kill(buildPid, "SIGKILL"));
  await waitFor(() => !processAlive(buildPid), 2_000, `build process ${buildPid} survived the hook`);
});

test("stopping the hook stops the build it started", async (t) => {
  const { buildPidFile, env } = fixture(t);
  const hook = spawn(process.execPath, [SCRIPT, "--files", "src/lib.rs"], { env, stdio: "ignore" });
  const exited = new Promise((resolveExit) => hook.once("exit", (status, signal) => resolveExit({ status, signal })));
  t.after(() => hook.exitCode === null && hook.kill("SIGKILL"));

  await waitFor(() => existsSync(buildPidFile) && readFileSync(buildPidFile, "utf8").trim() !== "", 5_000, "the fake build never started");
  const buildPid = readBuildPid(buildPidFile);
  t.after(() => processAlive(buildPid) && process.kill(buildPid, "SIGKILL"));
  hook.kill("SIGTERM");

  assert.deepEqual(await exited, { status: 143, signal: null });
  await waitFor(() => !processAlive(buildPid), 2_000, `build process ${buildPid} survived the stopped hook`);
});

test("another running Rust build skips the scan without starting Cargo", async (t) => {
  const { startedFile, env } = fixture(t);
  const busyMarker = "rust-complexity-signal-test-busy-build-7d21";
  const otherBuild = spawn(process.execPath, ["-e", "setTimeout(() => {}, 30_000)", busyMarker], { stdio: "ignore" });
  t.after(() => otherBuild.kill("SIGKILL"));
  await waitFor(() => spawnSync("ps", ["-axo", "command="], { encoding: "utf8" }).stdout.includes(busyMarker), 5_000, "busy marker process never appeared");

  const result = runSignal({ ...env, HSM_RUST_COMPLEXITY_BUSY_PATTERN: busyMarker });

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stderr, /Skipped: another Rust build is running/u, result.stderr);
  assert.equal(existsSync(startedFile), false, "Cargo must not start while another build runs");
});

test("free space below the build floor skips the scan without starting Cargo", (t) => {
  const { startedFile, env } = fixture(t);
  const result = runSignal({ ...env, HSM_RUST_COMPLEXITY_MIN_FREE_KIB: String(1024 ** 4) });

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stderr, /Skipped: .* GiB free is below the .* GiB build floor/u, result.stderr);
  assert.equal(existsSync(startedFile), false, "Cargo must not start below the free-space floor");
});
