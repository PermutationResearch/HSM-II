import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { chmodSync, mkdtempSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const fixture = mkdtempSync(join(tmpdir(), "company-os-native-doctor-"));
const secret = "fixture-control-token-that-must-never-be-printed";

function runDoctor(environment) {
  return new Promise((resolveRun, rejectRun) => {
    const child = spawn(
      "/bin/bash",
      [join(root, "scripts/company-os"), "doctor", "--execution-path", "codex", "--json", "--offline"],
      {
        cwd: root,
        env: { PATH: "/usr/local/bin:/usr/bin:/bin", ...environment },
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("error", rejectRun);
    child.on("close", (status) => resolveRun({ status, stdout, stderr }));
  });
}

function createExecutable(path) {
  writeFileSync(path, "#!/bin/sh\nexit 0\n");
  chmodSync(path, 0o755);
}

try {
  const missing = await runDoctor({});
  assert.equal(missing.status, 78, missing.stderr);
  const missingReport = JSON.parse(missing.stdout);
  assert.equal(missingReport.schema, "company_os.native_execution_doctor.v1");
  assert.equal(missingReport.execution_path, "codex");
  assert.equal(missingReport.status, "fail");
  assert.ok(missingReport.checks.some((check) => check.code === "vendor_shim_cmd_missing" && check.status === "fail"));

  const bin = join(fixture, "bin");
  const executor = join(fixture, "executor");
  mkdirSync(bin);
  mkdirSync(executor);
  const shim = join(bin, "vendor-cli-shim");
  const codex = join(bin, "codex");
  const codexTarget = join(bin, "codex-target");
  const node = join(bin, "node");
  const shimProgram = join(bin, "vendor-cli-shim.js");
  const mcpScript = join(executor, "mcp-server.js");
  const auth = join(fixture, "auth.json");
  writeFileSync(shim, `#!/bin/sh\nexec ${JSON.stringify(process.execPath)} "$@"\n`);
  chmodSync(shim, 0o755);
  writeFileSync(codexTarget, "fixture-native-binary\n");
  chmodSync(codexTarget, 0o755);
  symlinkSync(codexTarget, codex);
  writeFileSync(node, `#!/bin/sh\nexec ${JSON.stringify(process.execPath)} "$@"\n`);
  chmodSync(node, 0o755);
  writeFileSync(shimProgram, "// fixture shim\n");
  writeFileSync(mcpScript, "// fixture\n");
  writeFileSync(auth, JSON.stringify({ tokens: { access_token: "fixture-subscription-token" } }));
  chmodSync(auth, 0o600);

  const configuredEnvironment = {
    HSM_VENDOR_CLI_SHIM_CMD: shim,
    HSM_VENDOR_CLI_ARGS: shimProgram,
    HSM_VENDOR_CLI_EXEC_ALLOWLIST: shim,
    HSM_VENDOR_CLI_CODEX_BIN: codex,
    HSM_VENDOR_CLI_CODEX_AUTH_FILE: auth,
    HSM_EXECUTOR_MCP_COMMAND: node,
    HSM_EXECUTOR_MCP_SCRIPT: mcpScript,
    HSM_EXECUTOR_URL: "http://127.0.0.1:3849",
    HSM_EXECUTOR_CONTROL_TOKEN: secret,
  };
  const ready = await runDoctor(configuredEnvironment);
  assert.equal(ready.status, 0, ready.stderr);
  const readyReport = JSON.parse(ready.stdout);
  assert.equal(readyReport.status, "ready");
  assert.ok(readyReport.checks.length >= 8);
  assert.ok(readyReport.checks.every((check) => check.status === "pass"), JSON.stringify(readyReport));
  assert.ok(readyReport.checks.some((check) => check.code === "vendor_shim_program"));
  assert.doesNotMatch(`${ready.stdout}${ready.stderr}`, /fixture-control-token|fixture-subscription-token/);

  const offlineBeforeLauncher = await runDoctor({
    ...configuredEnvironment,
    HSM_EXECUTOR_CONTROL_TOKEN: "",
  });
  assert.equal(offlineBeforeLauncher.status, 0, offlineBeforeLauncher.stderr);
  const offlineBeforeLauncherReport = JSON.parse(offlineBeforeLauncher.stdout);
  assert.ok(offlineBeforeLauncherReport.checks.some(
    (check) => check.code === "executor_control_token_deferred" && check.status === "pass",
  ));

  const denied = await runDoctor({
    ...configuredEnvironment,
    HSM_VENDOR_CLI_EXEC_ALLOWLIST: join(bin, "different-shim"),
  });
  assert.equal(denied.status, 78, denied.stderr);
  const deniedReport = JSON.parse(denied.stdout);
  assert.ok(deniedReport.checks.some((check) => check.code === "vendor_shim_allowlist_mismatch" && check.status === "fail"));

  const invalidShimProgram = await runDoctor({
    ...configuredEnvironment,
    HSM_VENDOR_CLI_ARGS: "--not-a-program",
  });
  assert.equal(invalidShimProgram.status, 78, invalidShimProgram.stderr);
  const invalidShimProgramReport = JSON.parse(invalidShimProgram.stdout);
  assert.ok(invalidShimProgramReport.checks.some((check) => check.code === "vendor_shim_args_invalid"));

  console.log("PASS: native Codex doctor fails closed, validates the runnable path, and redacts credentials");
} finally {
  rmSync(fixture, { recursive: true, force: true });
}
