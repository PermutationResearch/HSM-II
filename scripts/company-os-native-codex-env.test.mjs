import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const helper = join(root, "scripts/company-os-native-codex-env.sh");
const fixture = mkdtempSync(join(tmpdir(), "company-os-native-codex-env-"));

function executable(path, body = "#!/bin/sh\nexit 0\n") {
  writeFileSync(path, body);
  chmodSync(path, 0o755);
}

function loadEnvironment(environment) {
  const script = [
    "set -euo pipefail",
    `ROOT=${JSON.stringify(root)}`,
    `source ${JSON.stringify(helper)}`,
    'printf \'%s\\n\' "${HSM_EXECUTION_BACKEND-}" "${HSM_EXECUTE_WORKER_BACKEND-}" "${HSM_EXECUTOR-}" "${HSM_VENDOR_CLI_SHIM_CMD-}" "${HSM_VENDOR_CLI_ARGS-}" "${HSM_VENDOR_CLI_EXEC_ALLOWLIST-}" "${HSM_VENDOR_CLI_CODEX_BIN-}" "${HSM_VENDOR_CLI_CODEX_AUTH_FILE-}" "${HSM_EXECUTOR_MCP_COMMAND-}" "${HSM_EXECUTOR_MCP_SCRIPT-}" "${HSM_EXECUTOR_URL-}"',
  ].join("\n");
  return spawnSync("/bin/bash", ["--noprofile", "--norc", "-c", script], {
    cwd: root,
    env: { PATH: "/usr/bin:/bin", ...environment },
    encoding: "utf8",
  });
}

try {
  const bin = join(fixture, "bin");
  const codexHome = join(fixture, "codex-home");
  mkdirSync(bin);
  mkdirSync(codexHome);
  executable(join(bin, "node"), `#!/bin/sh\nexec ${JSON.stringify(process.execPath)} "$@"\n`);
  writeFileSync(join(bin, "codex"), "fixture-native-binary\n");
  chmodSync(join(bin, "codex"), 0o755);
  writeFileSync(join(codexHome, "auth.json"), "{}\n");
  chmodSync(join(codexHome, "auth.json"), 0o600);

  const configured = loadEnvironment({
    PATH: `${bin}:/usr/bin:/bin`,
    CODEX_HOME: codexHome,
    HSM_EXECUTION_BACKEND: "codex",
    HSM_EXECUTOR_PORT: "4999",
  });
  assert.equal(configured.status, 0, configured.stderr);
  const [
    executionBackend,
    workerBackend,
    executorEnabled,
    shimCommand,
    shimArgs,
    shimAllowlist,
    codexBinary,
    authFile,
    mcpCommand,
    mcpScript,
    executorUrl,
  ] = configured.stdout.trimEnd().split("\n");
  assert.equal(executionBackend, "codex");
  assert.equal(workerBackend, "vendor_cli:codex");
  assert.equal(executorEnabled, "1");
  assert.equal(shimCommand, join(bin, "node"));
  assert.equal(shimArgs, join(root, "services/vendor-cli-shim/dist/index.js"));
  assert.equal(shimAllowlist, join(bin, "node"));
  assert.equal(codexBinary, realpathSync(join(bin, "codex")));
  assert.equal(authFile, join(codexHome, "auth.json"));
  assert.equal(mcpCommand, join(bin, "node"));
  assert.equal(mcpScript, join(root, "services/executor/dist/mcp-server.js"));
  assert.equal(executorUrl, "http://127.0.0.1:4999");

  const untouched = loadEnvironment({
    HSM_EXECUTION_BACKEND: "native",
    HSM_EXECUTE_WORKER_BACKEND: "fixture-backend",
    HSM_EXECUTOR: "0",
  });
  assert.equal(untouched.status, 0, untouched.stderr);
  const untouchedLines = untouched.stdout.trimEnd().split("\n");
  assert.deepEqual(untouchedLines.slice(0, 3), ["native", "fixture-backend", "0"]);

  const recommendationsOnly = loadEnvironment({
    PATH: `${bin}:/usr/bin:/bin`,
    CODEX_HOME: codexHome,
    HSM_EXECUTION_BACKEND: "native",
    HSM_EXECUTE_WORKER_BACKEND: "fixture-backend",
    HSM_EXECUTOR: "0",
    HSM_DECISION_CODEX_MODEL: "fixture-model",
  });
  assert.equal(recommendationsOnly.status, 0, recommendationsOnly.stderr);
  assert.deepEqual(recommendationsOnly.stdout.split("\n").slice(0, 11), [
    "native",
    "fixture-backend",
    "0",
    "",
    "",
    "",
    realpathSync(join(bin, "codex")),
    join(codexHome, "auth.json"),
    "",
    "",
    "",
  ]);

  const noNode = loadEnvironment({
    PATH: "/usr/bin:/bin",
    CODEX_HOME: codexHome,
    HSM_EXECUTION_BACKEND: "codex",
  });
  assert.notEqual(noNode.status, 0);
  assert.match(noNode.stderr, /requires an absolute Node\.js executable/);

  const launcher = readFileSync(join(root, "scripts/company-os-up.sh"), "utf8");
  const helperSource = launcher.indexOf('source "$ROOT/scripts/company-os-native-codex-env.sh"');
  const executorStart = launcher.indexOf("start_executor", helperSource);
  const liveDoctor = launcher.indexOf(
    'node "$ROOT/scripts/company-os-native-doctor.mjs" --execution-path codex',
    executorStart,
  );
  const consoleAdmission = launcher.indexOf(
    'if [[ "${HSM_COMPANY_OS_SKIP_CONSOLE:-0}" == "1" ]]',
    liveDoctor,
  );
  assert.ok(helperSource >= 0, "launcher must source the Codex environment contract");
  assert.ok(executorStart > helperSource, "executor must start after Codex environment selection");
  assert.ok(liveDoctor > executorStart, "live doctor must run after executor startup");
  assert.ok(consoleAdmission > liveDoctor, "live doctor must pass before the API is admitted");
  assert.match(
    launcher,
    /HSM_EXECUTION_BACKEND:-native\}" == "codex"[\s\S]*OpenRouter conversational fallback is unavailable/,
    "Codex worker startup must not require an unrelated OpenRouter credential",
  );

  console.log(
    "PASS: native Codex startup selects one complete, explicit vendor CLI execution path",
  );
} finally {
  rmSync(fixture, { recursive: true, force: true });
}
