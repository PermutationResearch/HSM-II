#!/usr/bin/env node
import { accessSync, constants, lstatSync, readFileSync, realpathSync, statSync } from "node:fs";

const args = process.argv.slice(2);
const json = args.includes("--json");
const offline = args.includes("--offline");
const pathIndex = args.indexOf("--execution-path");
const executionPath = pathIndex >= 0 ? args[pathIndex + 1]?.trim().toLowerCase() : "";

if (executionPath !== "codex" || args.some((arg, index) => (
  !["--json", "--offline", "--execution-path", "codex"].includes(arg)
  && index !== pathIndex + 1
))) {
  console.error("usage: company-os doctor --execution-path codex [--json] [--offline]");
  process.exit(64);
}

const checks = [];
function pass(code, message) {
  checks.push({ code, status: "pass", message });
}
function fail(code, message, hint) {
  checks.push({ code, status: "fail", message, ...(hint ? { hint } : {}) });
}

function configured(name, code, purpose) {
  const value = process.env[name]?.trim();
  if (!value) {
    fail(`${code}_missing`, `${purpose} is not configured.`, `Set ${name} to an explicit value.`);
    return null;
  }
  return value;
}

function regularFile(name, code, purpose, executable = false, rejectSymlink = false) {
  const path = configured(name, code, purpose);
  if (!path) return null;
  if (!path.startsWith("/")) {
    fail(`${code}_not_absolute`, `${purpose} must use an absolute path.`, `Set ${name} to an absolute path.`);
    return null;
  }
  try {
    const linkMetadata = lstatSync(path);
    const metadata = statSync(path);
    if ((rejectSymlink && linkMetadata.isSymbolicLink()) || !metadata.isFile()) {
      fail(`${code}_not_regular`, `${purpose} must resolve to a regular file${rejectSymlink ? " without a symlink" : ""}.`);
      return null;
    }
    if (executable) accessSync(path, constants.X_OK);
    pass(code, `${purpose} is available${executable ? " and executable" : ""}.`);
    return realpathSync(path);
  } catch {
    fail(`${code}_unavailable`, `${purpose} is unavailable${executable ? " or not executable" : ""}.`);
    return null;
  }
}

const shim = regularFile("HSM_VENDOR_CLI_SHIM_CMD", "vendor_shim_cmd", "Vendor CLI shim", true);
const shimArgs = configured(
  "HSM_VENDOR_CLI_ARGS",
  "vendor_shim_args",
  "Vendor CLI shim arguments",
);
if (shimArgs) {
  const fixedArgs = shimArgs.split(/\s+/u).filter(Boolean);
  const program = fixedArgs.length === 1 ? fixedArgs[0] : null;
  if (!program || !program.startsWith("/")) {
    fail(
      "vendor_shim_args_invalid",
      "The supported Codex path requires exactly one absolute vendor shim program argument.",
    );
  } else {
    try {
      if (!statSync(program).isFile()) throw new Error("not a file");
      pass("vendor_shim_program", "Vendor CLI shim program is available.");
    } catch {
      fail("vendor_shim_program_unavailable", "Vendor CLI shim program is unavailable.");
    }
  }
}
const allowlist = configured(
  "HSM_VENDOR_CLI_EXEC_ALLOWLIST",
  "vendor_shim_allowlist",
  "Vendor CLI execution allowlist",
);
if (allowlist && shim) {
  const permitted = allowlist.split(":").map((entry) => entry.trim()).filter(Boolean).some((entry) => {
    try { return realpathSync(entry) === shim; } catch { return false; }
  });
  if (permitted) pass("vendor_shim_allowlist", "Vendor CLI shim is present in the execution allowlist.");
  else fail("vendor_shim_allowlist_mismatch", "Vendor CLI shim is absent from the execution allowlist.");
}

regularFile("HSM_VENDOR_CLI_CODEX_BIN", "codex_binary", "Codex native binary", true);
regularFile("HSM_EXECUTOR_MCP_COMMAND", "executor_mcp_command", "Executor MCP command", true);
regularFile("HSM_EXECUTOR_MCP_SCRIPT", "executor_mcp_script", "Executor MCP script");

const authPath = regularFile(
  "HSM_VENDOR_CLI_CODEX_AUTH_FILE",
  "codex_subscription_auth",
  "Codex subscription auth file",
  false,
  true,
);
if (authPath) {
  try {
    const metadata = statSync(authPath);
    const privateMode = (metadata.mode & 0o7777) === 0o600;
    const owned = typeof process.getuid !== "function" || metadata.uid === process.getuid();
    const document = JSON.parse(readFileSync(authPath, "utf8"));
    const usableToken = typeof document?.tokens?.access_token === "string"
      && document.tokens.access_token.trim().length > 0;
    if (privateMode && owned && usableToken) {
      pass("codex_subscription_auth_private", "Codex subscription auth is private, owned, and usable.");
    } else {
      fail(
        "codex_subscription_auth_unsafe",
        "Codex subscription auth must be mode 0600, owned by this user, and contain a usable access token.",
      );
    }
  } catch {
    fail("codex_subscription_auth_malformed", "Codex subscription auth could not be safely parsed.");
  }
}

const executorUrl = configured("HSM_EXECUTOR_URL", "executor_url", "Executor URL");
let parsedExecutorUrl = null;
if (executorUrl) {
  try {
    parsedExecutorUrl = new URL(executorUrl);
    if (!["http:", "https:"].includes(parsedExecutorUrl.protocol)) throw new Error("unsupported protocol");
    pass("executor_url", "Executor URL is an absolute HTTP(S) URL.");
  } catch {
    fail("executor_url_invalid", "Executor URL must be an absolute HTTP(S) URL.");
  }
}

let controlToken = process.env.HSM_EXECUTOR_CONTROL_TOKEN?.trim() || null;
if (controlToken) {
  pass("executor_control_token", "Executor control token is configured and withheld from output.");
} else if (offline) {
  pass(
    "executor_control_token_deferred",
    "Executor control token will be generated by the launcher; connectivity was not requested.",
  );
} else {
  fail(
    "executor_control_token_missing",
    "Executor control token is not configured.",
    "Start through company-os-up.sh or set HSM_EXECUTOR_CONTROL_TOKEN explicitly.",
  );
}

if (!offline && parsedExecutorUrl && controlToken) {
  try {
    const healthUrl = new URL("/health", parsedExecutorUrl);
    const response = await fetch(healthUrl, {
      headers: { Authorization: `Bearer ${controlToken}` },
      signal: AbortSignal.timeout(3000),
    });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    pass("executor_reachable", "Executor health endpoint is reachable.");
  } catch {
    fail("executor_unreachable", "Executor health endpoint is not reachable.", "Start the executor and rerun the doctor.");
  }
}

const status = checks.some((check) => check.status === "fail") ? "fail" : "ready";
const report = {
  schema: "company_os.native_execution_doctor.v1",
  execution_path: executionPath,
  status,
  connectivity_checked: !offline,
  checks,
};

if (json) {
  console.log(JSON.stringify(report, null, 2));
} else {
  console.log(`Native ${executionPath} execution: ${status}`);
  for (const check of checks) console.log(`${check.status === "pass" ? "PASS" : "FAIL"} ${check.code}: ${check.message}`);
}
process.exit(status === "ready" ? 0 : 78);
