import test from "node:test";
import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";

const repoRoot = resolve(import.meta.dirname, "..");
const launcher = resolve(repoRoot, "scripts/company-os-up.sh");
const source = readFileSync(launcher, "utf8");

function launcherLockFunctions() {
  const start = source.indexOf("release_company_os_launcher_lock() {");
  const end = source.indexOf("\n\nacquire_company_os_launcher_lock\n", start);
  assert.notEqual(start, -1, "launcher lock release function must exist");
  assert.notEqual(end, -1, "launcher lock functions must be independently extractable");
  return source.slice(start, end);
}

function consoleLaunchFunctions() {
  const start = source.indexOf("prepare_hsm_console_binary() {");
  const end = source.indexOf("\n\nwait_console_health() {", start);
  assert.notEqual(start, -1, "console binary preparation function must exist");
  assert.notEqual(end, -1, "console launch functions must be independently extractable");
  return source.slice(start, end);
}

function consoleHealthFunctions() {
  const start = source.indexOf("prepare_hsm_console_binary() {");
  const end = source.indexOf("\n\nstart_beads_projection_sync() {", start);
  assert.notEqual(start, -1, "console binary preparation function must exist");
  assert.notEqual(end, -1, "console health functions must be independently extractable");
  return source.slice(start, end);
}

function projectionSupervisionFunctions() {
  const start = source.indexOf("start_beads_projection_sync() {");
  const end = source.indexOf('\n\nif [[ "${HSM_COMPANY_OS_SKIP_CONSOLE:-0}" != "1" ]]', start);
  assert.notEqual(start, -1, "projection start function must exist");
  assert.notEqual(end, -1, "projection supervision functions must be independently extractable");
  return source.slice(start, end);
}

function writeExecutable(path, body) {
  writeFileSync(path, `#!/usr/bin/env bash\nset -euo pipefail\n${body}`);
  chmodSync(path, 0o755);
}

function policy(backoff, startedAt, now, stableWindow = 30) {
  const start = source.indexOf("supervisor_restart_policy() {");
  const endMarker = "\n}\n\nsupervise_company_os_children() {";
  const end = source.indexOf(endMarker, start);
  assert.notEqual(start, -1, "restart policy function must exist");
  assert.notEqual(end, -1, "restart policy function must be independently extractable");
  const functionSource = source.slice(start, end + 2);
  const result = spawnSync(
    "bash",
    ["-c", `${functionSource}\nsupervisor_restart_policy "$1" "$2" "$3"`, "probe", String(backoff), String(startedAt), String(now)],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...process.env,
        HSM_SUPERVISOR_STABLE_UPTIME_SECONDS: String(stableWindow),
      },
    },
  );
  assert.equal(result.status, 0, result.stderr || result.stdout);
  return result.stdout.trim();
}

test("restart policy preserves exponential backoff until stable uptime", () => {
  assert.equal(policy(1, 995, 1000), "1 2");
  assert.equal(policy(2, 995, 1000), "2 4");
  assert.equal(policy(30, 995, 1000), "30 30");
  assert.equal(policy(16, 900, 1000), "1 1");
});

test("default startup initializes the worker backend before provider-specific branches", () => {
  const defaultsStart = source.indexOf("# Canonical default: OpenRouter free.");
  const providerBranch = source.indexOf(
    'if [[ "${HSM_EXECUTION_BACKEND}" == "claude" ]]',
    defaultsStart,
  );
  assert.notEqual(defaultsStart, -1);
  assert.notEqual(providerBranch, -1);
  const canonicalDefaults = source.slice(defaultsStart, providerBranch);
  assert.match(
    canonicalDefaults,
    /export HSM_EXECUTE_WORKER_BACKEND="\$\{HSM_EXECUTE_WORKER_BACKEND:-hsm_native_worker\}"/,
  );
});

test("an explicit chat-provider preset replaces stale provider-order fallback", () => {
  const presetStart = source.indexOf(
    'if [[ -n "${HSM_COMPANY_OS_CHAT_PROVIDER_PRESET:-}" ]]',
  );
  const openRouterStack = source.indexOf(
    'if [[ "${HSM_OPENROUTER_STACK:-0}" == "1"',
    presetStart,
  );
  assert.notEqual(presetStart, -1);
  assert.notEqual(openRouterStack, -1);
  const presetContract = source.slice(presetStart, openRouterStack);
  assert.match(presetContract, /export HSM_AGENT_CHAT_PROVIDER=/);
  assert.match(
    presetContract,
    /export HSM_LLM_PROVIDER_ORDER="\$HSM_AGENT_CHAT_PROVIDER"/,
  );
  assert.match(
    source.slice(openRouterStack, source.indexOf("\n", openRouterStack)),
    /HSM_COMPANY_OS_CHAT_PROVIDER_PRESET/,
  );
});

test("the selected provider branch pins the complete worker provider order", () => {
  const providerStart = source.indexOf(
    'if [[ "${HSM_AGENT_CHAT_PROVIDER}" == "ollama" ]]',
  );
  const providerEnd = source.indexOf(
    "\n  fi\nfi\n\nensure_executor_source_admin_token",
    providerStart,
  );
  assert.notEqual(providerStart, -1);
  assert.notEqual(providerEnd, -1);
  const providerContract = source.slice(providerStart, providerEnd);
  assert.match(providerContract, /export HSM_LLM_PROVIDER_ORDER=ollama/);
  assert.match(providerContract, /export HSM_LLM_PROVIDER_ORDER=vllm/);
  assert.match(providerContract, /export HSM_LLM_PROVIDER_ORDER=openrouter/);
  assert.doesNotMatch(
    providerContract,
    /HSM_LLM_PROVIDER_ORDER="\$\{HSM_LLM_PROVIDER_ORDER:-/,
  );
});

test("console, UI, projection, and Beads outbox supervision use measured child start times", () => {
  assert.match(source, /HSM_STARTED_AT="\$\(date \+%s\)"/);
  assert.match(source, /NEXT_STARTED_AT="\$\(date \+%s\)"/);
  assert.match(source, /BEADS_SYNC_STARTED_AT="\$\(date \+%s\)"/);
  assert.match(source, /BEADS_OUTBOX_STARTED_AT="\$\(date \+%s\)"/);

  for (const [backoff, startedAt] of [
    ["console_backoff", "HSM_STARTED_AT"],
    ["next_backoff", "NEXT_STARTED_AT"],
    ["beads_backoff", "BEADS_SYNC_STARTED_AT"],
    ["beads_outbox_backoff", "BEADS_OUTBOX_STARTED_AT"],
    ["world_repair_backoff", "WORLD_REPAIR_STARTED_AT"],
  ]) {
    assert.match(
      source,
      new RegExp(`supervisor_restart_policy "\\$${backoff}" "\\$\\{${startedAt}:-0\\}"`),
    );
  }

  assert.doesNotMatch(source, /kill -0[^\n]+\n\s+[a-z_]+_backoff=1/);
  assert.match(source, /A process that stayed alive while failing its health probe/);
  assert.match(source, /HSM_STARTED_AT=0/);
  assert.match(source, /export HSM_BR_BV_BINDING_FILE=/);
  assert.equal((source.match(/local binding_file="\$\{HSM_BR_BV_BINDING_FILE/g) ?? []).length, 3);
  assert.match(source, /HSM_BEADS_PROJECTION_PID_FILE/);
  assert.match(source, /beads-projection-sync\.pid/);
  assert.match(source, /HSM_BEADS_OUTBOX_PID_FILE/);
  assert.match(source, /beads-outbox-worker\.pid/);
  assert.match(source, /HSM_COMPANY_OS_SKIP_NEXT/);
  assert.match(source, /supervising Company OS API and sidecars without starting the Company Console UI/);
});

test("projection child exit is detected and restarted by the parent supervisor", async () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-beads-projection-supervision-"));
  const binDir = resolve(fixture, "bin");
  const bindingFile = resolve(fixture, "binding.env");
  const launchLog = resolve(fixture, "launch.log");
  mkdirSync(binDir, { recursive: true });
  writeFileSync(bindingFile, "HSM_COMPANY_ID=test\n", { mode: 0o600 });
  writeExecutable(
    resolve(binDir, "node"),
    'printf "launch\\n" >> "$HSM_TEST_NODE_LOG"\nexit 7\n',
  );

  const supervisor = spawn(
    "bash",
    [
      "-c",
      `${projectionSupervisionFunctions()}\nROOT="$1"\nHSM_BR_BV_BINDING_FILE="$2"\nHSM_COMPANY_OS_AUTH_HOME="$3"\nHSM_BEADS_PROJECTION_SYNC_INTERVAL_MS=1\nHSM_COMPANY_OS_SKIP_CONSOLE=1\nBEADS_SYNC_PID=""\nBEADS_SYNC_STARTED_AT=0\nBEADS_SYNC_ENABLED=0\nsleep() { :; }\nstart_beads_projection_sync\nsupervise_company_os_children`,
      "probe",
      repoRoot,
      bindingFile,
      fixture,
    ],
    {
      cwd: repoRoot,
      env: {
        ...process.env,
        PATH: `${binDir}:${process.env.PATH}`,
        HSM_TEST_NODE_LOG: launchLog,
      },
      stdio: ["ignore", "ignore", "ignore"],
    },
  );

  const deadline = Date.now() + 2_000;
  while (
    Date.now() < deadline
    && (!existsSync(launchLog) || readFileSync(launchLog, "utf8").trim().split("\n").length < 2)
  ) {
    await new Promise((resolveWait) => setTimeout(resolveWait, 10));
  }
  supervisor.kill("SIGTERM");
  await once(supervisor, "exit");
  assert.equal(existsSync(launchLog), true, "projection child was never launched");
  assert.ok(
    readFileSync(launchLog, "utf8").trim().split("\n").length >= 2,
    "projection child exit was not restarted",
  );
});

test("Beads outbox child exit is detected and restarted by the parent supervisor", async () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-beads-outbox-supervision-"));
  const binDir = resolve(fixture, "bin");
  const bindingFile = resolve(fixture, "binding.env");
  const launchLog = resolve(fixture, "outbox-launch.log");
  mkdirSync(binDir, { recursive: true });
  writeFileSync(bindingFile, "HSM_COMPANY_ID=test\n", { mode: 0o600 });
  writeExecutable(
    resolve(binDir, "node"),
    'if [[ "$*" == *"--config-check"* ]]; then exit 0; fi\nprintf "launch\\n" >> "$HSM_TEST_NODE_LOG"\nexit 7\n',
  );

  const supervisor = spawn(
    "bash",
    [
      "-c",
      `${projectionSupervisionFunctions()}\nROOT="$1"\nHSM_BR_BV_BINDING_FILE="$2"\nHSM_COMPANY_OS_AUTH_HOME="$3"\nHSM_BEADS_PROJECTION_SYNC=0\nHSM_COMPANY_OS_SKIP_CONSOLE=1\nBEADS_SYNC_PID=""\nBEADS_SYNC_STARTED_AT=0\nBEADS_SYNC_ENABLED=0\nBEADS_OUTBOX_PID=""\nBEADS_OUTBOX_STARTED_AT=0\nBEADS_OUTBOX_ENABLED=0\nsleep() { :; }\nstart_beads_outbox_worker\nsupervise_company_os_children`,
      "probe",
      repoRoot,
      bindingFile,
      fixture,
    ],
    {
      cwd: repoRoot,
      env: {
        ...process.env,
        PATH: `${binDir}:${process.env.PATH}`,
        HSM_TEST_NODE_LOG: launchLog,
      },
      stdio: ["ignore", "ignore", "ignore"],
    },
  );

  const deadline = Date.now() + 2_000;
  while (
    Date.now() < deadline
    && (!existsSync(launchLog) || readFileSync(launchLog, "utf8").trim().split("\n").length < 2)
  ) {
    await new Promise((resolveWait) => setTimeout(resolveWait, 10));
  }
  supervisor.kill("SIGTERM");
  await once(supervisor, "exit");
  assert.equal(existsSync(launchLog), true, "Beads outbox child was never launched");
  assert.ok(
    readFileSync(launchLog, "utf8").trim().split("\n").length >= 2,
    "Beads outbox child exit was not restarted",
  );
});

test("a transient start failure does not silently retire a sidecar from supervision", async () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-beads-outbox-transient-"));
  const binDir = resolve(fixture, "bin");
  const bindingFile = resolve(fixture, "binding.env");
  const launchLog = resolve(fixture, "outbox-launch.log");
  const configCount = resolve(fixture, "config-check.count");
  mkdirSync(binDir, { recursive: true });
  writeFileSync(bindingFile, "HSM_COMPANY_ID=test\n", { mode: 0o600 });
  // The second config probe fails the way a restart attempt does while the
  // console it reads its binding through is still down. That window must not
  // retire the executor: it is exactly when the five-loop proof kills the
  // console and then waits for the outbox sidecar to rotate its PID.
  writeExecutable(
    resolve(binDir, "node"),
    'if [[ "$*" == *"--config-check"* ]]; then\n'
      + '  count="$(cat "$HSM_TEST_CONFIG_COUNT" 2>/dev/null || printf 0)"\n'
      + "  count=$((count + 1))\n"
      + '  printf "%s\\n" "$count" > "$HSM_TEST_CONFIG_COUNT"\n'
      + "  if (( count == 2 )); then exit 1; fi\n"
      + "  exit 0\n"
      + "fi\n"
      + 'printf "launch\\n" >> "$HSM_TEST_NODE_LOG"\nexit 7\n',
  );

  const supervisor = spawn(
    "bash",
    [
      "-c",
      `${projectionSupervisionFunctions()}\nROOT="$1"\nHSM_BR_BV_BINDING_FILE="$2"\nHSM_COMPANY_OS_AUTH_HOME="$3"\nHSM_BEADS_PROJECTION_SYNC=0\nHSM_COMPANY_OS_SKIP_CONSOLE=1\nBEADS_SYNC_PID=""\nBEADS_SYNC_STARTED_AT=0\nBEADS_SYNC_ENABLED=0\nBEADS_OUTBOX_PID=""\nBEADS_OUTBOX_STARTED_AT=0\nBEADS_OUTBOX_ENABLED=0\nsleep() { :; }\nstart_beads_outbox_worker\nsupervise_company_os_children`,
      "probe",
      repoRoot,
      bindingFile,
      fixture,
    ],
    {
      cwd: repoRoot,
      env: {
        ...process.env,
        PATH: `${binDir}:${process.env.PATH}`,
        HSM_TEST_NODE_LOG: launchLog,
        HSM_TEST_CONFIG_COUNT: configCount,
      },
      stdio: ["ignore", "ignore", "ignore"],
    },
  );

  const deadline = Date.now() + 5_000;
  while (
    Date.now() < deadline
    && (!existsSync(launchLog) || readFileSync(launchLog, "utf8").trim().split("\n").length < 2)
  ) {
    await new Promise((resolveWait) => setTimeout(resolveWait, 10));
  }
  supervisor.kill("SIGTERM");
  await once(supervisor, "exit");
  assert.equal(existsSync(launchLog), true, "Beads outbox child was never launched");
  assert.ok(
    readFileSync(launchLog, "utf8").trim().split("\n").length >= 2,
    "a single failed config probe permanently retired the Beads outbox executor from supervision",
  );
});

test("a sidecar turned off by configuration is never launched by the supervisor", async () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-beads-outbox-disabled-"));
  const binDir = resolve(fixture, "bin");
  const bindingFile = resolve(fixture, "binding.env");
  const launchLog = resolve(fixture, "outbox-launch.log");
  mkdirSync(binDir, { recursive: true });
  writeFileSync(bindingFile, "HSM_COMPANY_ID=test\n", { mode: 0o600 });
  writeExecutable(
    resolve(binDir, "node"),
    'printf "launch\\n" >> "$HSM_TEST_NODE_LOG"\nexit 7\n',
  );

  // The inverse of the transient-failure guarantee. Widening supervision from
  // "currently running" to "configuration wants it" must not widen it as far as
  // a sidecar switched off on purpose: off is a stable decision, not a start
  // that failed. This pins the launch boundary only — the early return means an
  // extra supervision pass is unobservable here, so it proves the disabled
  // sidecar is never started, not that it is never reconsidered.
  const supervisor = spawn(
    "bash",
    [
      "-c",
      `${projectionSupervisionFunctions()}\nROOT="$1"\nHSM_BR_BV_BINDING_FILE="$2"\nHSM_COMPANY_OS_AUTH_HOME="$3"\nHSM_BEADS_PROJECTION_SYNC=0\nHSM_BEADS_OUTBOX_WORKER=0\nHSM_COMPANY_OS_SKIP_CONSOLE=1\nBEADS_SYNC_PID=""\nBEADS_SYNC_STARTED_AT=0\nBEADS_SYNC_ENABLED=0\nBEADS_OUTBOX_PID=""\nBEADS_OUTBOX_STARTED_AT=0\nBEADS_OUTBOX_ENABLED=0\nsleep() { :; }\nstart_beads_projection_sync\nstart_beads_outbox_worker\nsupervise_company_os_children`,
      "probe",
      repoRoot,
      bindingFile,
      fixture,
    ],
    {
      cwd: repoRoot,
      env: {
        ...process.env,
        PATH: `${binDir}:${process.env.PATH}`,
        HSM_TEST_NODE_LOG: launchLog,
      },
      stdio: ["ignore", "ignore", "ignore"],
    },
  );

  await new Promise((resolveWait) => setTimeout(resolveWait, 1_000));
  supervisor.kill("SIGTERM");
  await once(supervisor, "exit");
  assert.equal(
    existsSync(launchLog),
    false,
    "a sidecar disabled by configuration was launched by the supervisor",
  );
});

for (const [service, start, pidVariable, pidFileVariable] of [
  ["console", "start_hsm_console default", "HSM_PID", "HSM_CONSOLE_PID_FILE"],
  ["projection", "start_beads_projection_sync", "BEADS_SYNC_PID", "HSM_BEADS_PROJECTION_PID_FILE"],
  ["outbox", "start_beads_outbox_worker", "BEADS_OUTBOX_PID", "HSM_BEADS_OUTBOX_PID_FILE"],
]) {
  test(`${service} PID-file write failure does not stop the API or launcher`, () => {
    const fixture = mkdtempSync(resolve(tmpdir(), "hsm-pid-write-failure-"));
    const binDir = resolve(fixture, "bin");
    const targetDir = resolve(fixture, "target", "debug");
    const blockedPidFile = resolve(fixture, "pid-is-a-directory");
    for (const dir of [binDir, targetDir, blockedPidFile]) mkdirSync(dir, { recursive: true });
    writeFileSync(resolve(fixture, "binding.env"), "HSM_COMPANY_ID=test\n");
    writeExecutable(resolve(binDir, "node"), 'if [[ "$*" == *"--config-check"* ]]; then exit 0; fi\nexec sleep 30\n');
    writeExecutable(resolve(targetDir, "hsm_console"), "exec sleep 30\n");
    try {
      const result = spawnSync("bash", ["-c", `
set -euo pipefail
${consoleLaunchFunctions()}
${projectionSupervisionFunctions()}
HSM_PID=""
BEADS_SYNC_PID=""
BEADS_OUTBOX_PID=""
cleanup() {
  for child in "$HSM_PID" "$BEADS_SYNC_PID" "$BEADS_OUTBOX_PID"; do
    if [[ -n "$child" ]]; then
      kill "$child" 2>/dev/null || true
      wait "$child" 2>/dev/null || true
    fi
  done
}
trap cleanup EXIT
${service === "console" ? "" : "sleep 30 & HSM_PID=$!"}
${start}
kill -0 "$HSM_PID"
kill -0 "$${pidVariable}"
printf 'API and worker remain alive; launcher continued\\n'
`], {
        cwd: repoRoot,
        encoding: "utf8",
        timeout: 5_000,
        env: {
          ...process.env,
          PATH: `${binDir}:${process.env.PATH}`,
          ROOT: repoRoot,
          CONSOLE_ORIGIN: "http://127.0.0.1:0",
          HSM_CONSOLE_PORT: "0",
          HSM_COMPANY_OS_SKIP_BUILD: "1",
          HSM_COMPANY_OS_RELEASE: "0",
          CARGO_TARGET_DIR: resolve(fixture, "target"),
          HSM_BR_BV_BINDING_FILE: resolve(fixture, "binding.env"),
          HSM_COMPANY_OS_AUTH_HOME: fixture,
          HSM_BEADS_PROJECTION_SYNC: "1",
          HSM_BEADS_OUTBOX_WORKER: "1",
          [pidFileVariable]: blockedPidFile,
        },
      });
      assert.equal(result.status, 0, result.stderr || result.stdout);
      assert.match(result.stdout, /API and worker remain alive; launcher continued/);
      assert.match(result.stderr, /warning:.*PID/);
    } finally {
      rmSync(fixture, { recursive: true, force: true });
    }
  });
}

test("console supervision builds once and relaunches the exact verified binary without Cargo", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-company-os-build-once-"));
  const binDir = resolve(fixture, "bin");
  const targetDir = resolve(fixture, "target", "debug");
  const authDir = resolve(fixture, "auth");
  const cargoLog = resolve(fixture, "cargo.log");
  const launchLog = resolve(fixture, "launch.log");
  mkdirSync(binDir, { recursive: true });
  mkdirSync(targetDir, { recursive: true });
  writeExecutable(resolve(binDir, "cargo"), 'printf "cargo\\n" >> "$HSM_TEST_CARGO_LOG"\n');
  writeExecutable(
    resolve(targetDir, "hsm_console"),
    'printf "%s\\n" "$0" >> "$HSM_TEST_LAUNCH_LOG"\n',
  );

  const result = spawnSync(
    "bash",
    [
      "-c",
      `${consoleLaunchFunctions()}\nROOT="$1"\nCONSOLE_ORIGIN="http://127.0.0.1:43847"\nHSM_CONSOLE_PORT=43847\nHSM_CONSOLE_BUILD_COMPLETE=0\nHSM_CONSOLE_BINARY=""\nstart_hsm_console default\nwait "$HSM_PID"\nstart_hsm_console fallback_nosrt\nwait "$HSM_PID"`,
      "probe",
      fixture,
    ],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...process.env,
        CARGO_TARGET_DIR: resolve(fixture, "target"),
        PATH: `${binDir}:${process.env.PATH}`,
        HSM_COMPANY_OS_AUTH_HOME: authDir,
        HSM_TEST_CARGO_LOG: cargoLog,
        HSM_TEST_LAUNCH_LOG: launchLog,
      },
    },
  );
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.equal(readFileSync(cargoLog, "utf8"), "cargo\n");
  assert.deepEqual(readFileSync(launchLog, "utf8").trim().split("\n"), [
    resolve(targetDir, "hsm_console"),
    resolve(targetDir, "hsm_console"),
  ]);
});

test("skip-build requires an existing executable hsm_console binary", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-company-os-skip-build-"));
  const result = spawnSync(
    "bash",
    [
      "-c",
      `${consoleLaunchFunctions()}\nROOT="$1"\nHSM_CONSOLE_BUILD_COMPLETE=0\nHSM_CONSOLE_BINARY=""\nHSM_COMPANY_OS_SKIP_BUILD=1\nprepare_hsm_console_binary`,
      "probe",
      fixture,
    ],
    { cwd: repoRoot, encoding: "utf8" },
  );
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /requires an existing executable/);
});

test("a missing cached console binary is rebuilt on startup retry", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-company-os-rebuild-missing-console-"));
  const binary = resolve(fixture, "target", "debug", "hsm_console");
  const cargoLog = resolve(fixture, "cargo.log");
  const result = spawnSync(
    "bash",
    [
      "-c",
      `${consoleLaunchFunctions()}
ROOT="$1"
HSM_CONSOLE_BUILD_COMPLETE=1
HSM_CONSOLE_BINARY="$CARGO_TARGET_DIR/debug/hsm_console"
HSM_COMPANY_OS_SKIP_BUILD=0
cargo() {
  printf '%s\\n' "$*" >> "$HSM_TEST_CARGO_LOG"
  mkdir -p "$CARGO_TARGET_DIR/debug"
  printf '#!/bin/sh\\nexit 0\\n' > "$CARGO_TARGET_DIR/debug/hsm_console"
  chmod +x "$CARGO_TARGET_DIR/debug/hsm_console"
}
prepare_hsm_console_binary`,
      "probe",
      fixture,
    ],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...process.env,
        CARGO_TARGET_DIR: resolve(fixture, "target"),
        HSM_TEST_CARGO_LOG: cargoLog,
      },
    },
  );
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.match(readFileSync(cargoLog, "utf8"), /build --bin hsm_console/);
  assert.equal(existsSync(binary), true);
});

test("configured S3 store compiles the blob feature into the console", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-company-os-s3-build-"));
  const binary = resolve(fixture, "target", "debug", "hsm_console");
  const cargoLog = resolve(fixture, "cargo.log");
  mkdirSync(resolve(fixture, "target", "debug"), { recursive: true });
  writeExecutable(binary, "exit 0\n");
  const result = spawnSync(
    "bash",
    [
      "-c",
      `${consoleLaunchFunctions()}
ROOT="$1"
HSM_CONSOLE_BUILD_COMPLETE=0
HSM_COMPANY_OS_SKIP_BUILD=0
cargo() { printf '%s\\n' "$*" >> "$HSM_TEST_CARGO_LOG"; }
prepare_hsm_console_binary`,
      "probe",
      fixture,
    ],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...process.env,
        CARGO_TARGET_DIR: resolve(fixture, "target"),
        HSM_OBJECT_STORE: "s3",
        HSM_TEST_CARGO_LOG: cargoLog,
      },
    },
  );
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.match(readFileSync(cargoLog, "utf8"), /build --bin hsm_console --features s3-object-storage/);
});

test("enabled ledger span projection compiles the OTLP feature into the console", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-company-os-otlp-build-"));
  const binary = resolve(fixture, "target", "debug", "hsm_console");
  const cargoLog = resolve(fixture, "cargo.log");
  mkdirSync(resolve(fixture, "target", "debug"), { recursive: true });
  writeExecutable(binary, "exit 0\n");
  const { HSM_OBJECT_STORE: _unusedStore, ...baseEnv } = process.env;
  const result = spawnSync(
    "bash",
    [
      "-c",
      `${consoleLaunchFunctions()}
ROOT="$1"
HSM_CONSOLE_BUILD_COMPLETE=0
HSM_COMPANY_OS_SKIP_BUILD=0
cargo() { printf '%s\\n' "$*" >> "$HSM_TEST_CARGO_LOG"; }
prepare_hsm_console_binary`,
      "probe",
      fixture,
    ],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...baseEnv,
        CARGO_TARGET_DIR: resolve(fixture, "target"),
        HSM_OTEL_LEDGER_PROJECTION: "1",
        HSM_TEST_CARGO_LOG: cargoLog,
      },
    },
  );
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.match(readFileSync(cargoLog, "utf8"), /build --bin hsm_console --features otlp-telemetry/);
});

test("early hsm_console exit reports the child status alongside migration output", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-company-os-early-exit-"));
  const binary = resolve(fixture, "hsm_console");
  writeExecutable(
    binary,
    'printf "Error: migration 20260828080000 was previously applied but is missing in the resolved migrations\\n" >&2\nexit 42\n',
  );

  const result = spawnSync(
    "bash",
    [
      "-c",
      `${consoleHealthFunctions()}
ROOT="$1"
CONSOLE_ORIGIN="http://127.0.0.1:43849"
HEALTH_URL="$CONSOLE_ORIGIN/api/company/health"
HSM_CONSOLE_PORT=43849
HSM_COMPANY_OS_AUTH_HOME="$2"
HSM_CONSOLE_BUILD_COMPLETE=1
HSM_CONSOLE_BINARY="$3"
start_hsm_console default
wait_console_health`,
      "probe",
      repoRoot,
      fixture,
      binary,
    ],
    { cwd: repoRoot, encoding: "utf8" },
  );

  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /migration 20260828080000 was previously applied/);
  assert.match(result.stderr, /hsm_console exited during startup with status 42/);
});

test("one launcher atomically owns the entire supervisor tree", async () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-company-os-launcher-lock-"));
  const lockDir = resolve(fixture, "launcher.lock");
  const functions = launcherLockFunctions();
  const env = {
    ...process.env,
    HSM_CONSOLE_PORT: "43847",
    HSM_COMPANY_OS_AUTH_HOME: fixture,
    HSM_COMPANY_OS_LAUNCHER_LOCK_DIR_OVERRIDE: lockDir,
  };
  const holder = spawn(
    "bash",
    ["-c", `${functions}\nROOT="$PWD"\nCOMPANY_OS_LAUNCHER_LOCK_DIR=""\nacquire_company_os_launcher_lock\nprintf 'ready\\n'\nIFS= read -r _\nrelease_company_os_launcher_lock`],
    { cwd: repoRoot, env, stdio: ["pipe", "pipe", "pipe"] },
  );
  const [ready] = await once(holder.stdout, "data");
  assert.equal(ready.toString(), "ready\n");

  const contender = spawnSync(
    "bash",
    ["-c", `${functions}\nROOT="$PWD"\nCOMPANY_OS_LAUNCHER_LOCK_DIR=""\nacquire_company_os_launcher_lock`],
    { cwd: repoRoot, env, encoding: "utf8" },
  );
  assert.notEqual(contender.status, 0);
  assert.match(contender.stderr, /launcher already owns port 43847/);

  holder.stdin.end("\n");
  const [holderStatus] = await once(holder, "exit");
  assert.equal(holderStatus, 0);

  const successor = spawnSync(
    "bash",
    ["-c", `${functions}\nROOT="$PWD"\nCOMPANY_OS_LAUNCHER_LOCK_DIR=""\nacquire_company_os_launcher_lock\nrelease_company_os_launcher_lock`],
    { cwd: repoRoot, env, encoding: "utf8" },
  );
  assert.equal(successor.status, 0, successor.stderr || successor.stdout);
});

test("launcher reclaims a stale lock when its dead owner PID is reused by itself", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-company-os-launcher-pid-reuse-"));
  const lockDir = resolve(fixture, "launcher.lock");
  const functions = launcherLockFunctions();
  const result = spawnSync(
    "bash",
    [
      "-c",
      `set -euo pipefail\n${functions}\nROOT="$PWD"\nCOMPANY_OS_LAUNCHER_LOCK_DIR=""\nmkdir -m 700 "$HSM_COMPANY_OS_LAUNCHER_LOCK_DIR_OVERRIDE"\nprintf '%s\\n' "$$" > "$HSM_COMPANY_OS_LAUNCHER_LOCK_DIR_OVERRIDE/owner.pid"\nacquire_company_os_launcher_lock\nrelease_company_os_launcher_lock`,
    ],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...process.env,
        HSM_CONSOLE_PORT: "43848",
        HSM_COMPANY_OS_AUTH_HOME: fixture,
        HSM_COMPANY_OS_LAUNCHER_LOCK_DIR_OVERRIDE: lockDir,
      },
    },
  );
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.equal(existsSync(lockDir), false);
});

function sidecarFlagFunctions() {
  const start = source.indexOf('CALLER_OWNED_SIDECAR_FLAGS="');
  const end = source.indexOf("\ncapture_caller_sidecar_flags\n", start);
  assert.notEqual(start, -1, "caller-owned sidecar flag list must exist");
  assert.notEqual(end, -1, "sidecar flag functions must be independently extractable");
  return source.slice(start, end);
}

function runSidecarFlags(callerEnv, envFileLines) {
  const env = { ...process.env };
  for (const name of ["HSM_EXTRACTED_HARNESSES", "HSM_CLAUDE_HARNESS", "HSM_AGENT_CHAT_HARNESS"]) {
    delete env[name];
  }
  Object.assign(env, callerEnv);
  return spawnSync(
    "bash",
    [
      "-c",
      `set -euo pipefail\n${sidecarFlagFunctions()}\ncapture_caller_sidecar_flags\nset -a\n${envFileLines}\nset +a\nrestore_caller_sidecar_flags\nprintf '%s %s %s' "$HSM_EXTRACTED_HARNESSES" "$HSM_CLAUDE_HARNESS" "$HSM_AGENT_CHAT_HARNESS"`,
    ],
    { cwd: repoRoot, env, encoding: "utf8" },
  );
}

test("sidecar flags from env files do not boot eval harnesses", () => {
  const result = runSidecarFlags(
    {},
    "HSM_EXTRACTED_HARNESSES=1\nHSM_CLAUDE_HARNESS=1\nHSM_AGENT_CHAT_HARNESS=1",
  );
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, "0 0 0", "env-file sidecar flags must be forced off");
  assert.match(result.stderr, /ignoring HSM_EXTRACTED_HARNESSES=1 from env files/);
});

test("sidecar flags set by the launching shell win over env files", () => {
  const result = runSidecarFlags(
    { HSM_CLAUDE_HARNESS: "1" },
    "HSM_EXTRACTED_HARNESSES=1\nHSM_CLAUDE_HARNESS=0",
  );
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, "0 1 0", "the caller's HSM_CLAUDE_HARNESS=1 must survive dotenv loading");
  assert.doesNotMatch(result.stderr, /HSM_CLAUDE_HARNESS=/);
});

test("world repair sidecar remains off until explicitly opted in", () => {
  const environment = { ...process.env }; delete environment.HSM_WORLD_REPAIR_WORKER;
  const result = spawnSync('bash', ['-c', `${projectionSupervisionFunctions()}\nROOT=/does-not-exist\nstart_world_repair_worker\nprintf '%s %s' "$WORLD_REPAIR_DESIRED" "$WORLD_REPAIR_ENABLED"`], { encoding: 'utf8', env: environment });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, '0 0');
});
