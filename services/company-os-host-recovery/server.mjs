#!/usr/bin/env node

/**
 * Small, independently supervised host-control boundary for Company OS.
 *
 * This is intentionally not a general shell endpoint.  The only effectful
 * operation is POST /recover, which runs the canonical Company OS launcher
 * with fixed arguments and then verifies the local Console/AgentChat health
 * endpoints.  Tailscale Serve inspection/repair is also fixed to the known
 * Company OS ports.
 */

import { createHash, randomUUID, timingSafeEqual } from "node:crypto";
import { createServer } from "node:http";
import { chmodSync, closeSync, existsSync, mkdirSync, openSync } from "node:fs";
import { readFile, stat } from "node:fs/promises";
import { spawn } from "node:child_process";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const MODULE_DIR = dirname(fileURLToPath(import.meta.url));
const DEFAULT_REPOSITORY_ROOT = resolve(MODULE_DIR, "../..");
const DEFAULT_RECOVERY_PORT = 3070;
const DEFAULT_CONSOLE_PORT = 3050;
const DEFAULT_API_PORT = 3847;
const DEFAULT_START_TIMEOUT_MS = 180_000;
const DEFAULT_COMMAND_TIMEOUT_MS = 5_000;
const DEFAULT_PROBE_TIMEOUT_MS = 2_000;
const DEFAULT_MAX_BODY_BYTES = 8 * 1024;
const DEFAULT_POLL_INTERVAL_MS = 1_000;
const DEFAULT_TOKEN_FILE = join(homedir(), ".hsmii", "company-os-recovery.bearer");

export const HOST_RECOVERY_SCHEMA = "hsm.company_os.host_recovery.v1";
export const RECOVERY_ACTION = "company_os_host_recover";

function positiveInteger(value, fallback) {
  const parsed = Number(value);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : fallback;
}

function configuredPort(value, fallback) {
  const parsed = Number(value);
  return Number.isInteger(parsed) && parsed >= 1 && parsed <= 65_535 ? parsed : fallback;
}

function jsonResponse(response, status, value) {
  const body = JSON.stringify(value);
  response.writeHead(status, {
    "content-type": "application/json; charset=utf-8",
    "cache-control": "no-store",
    "content-length": Buffer.byteLength(body),
  });
  response.end(body);
}

function textResponse(response, status, body) {
  response.writeHead(status, {
    "content-type": "text/plain; charset=utf-8",
    "cache-control": "no-store",
    "content-length": Buffer.byteLength(body),
  });
  response.end(body);
}

function noContent(response, status = 204) {
  response.writeHead(status, { "cache-control": "no-store" });
  response.end();
}

function constantTimeEqual(left, right) {
  const leftBytes = Buffer.from(String(left));
  const rightBytes = Buffer.from(String(right));
  if (leftBytes.length !== rightBytes.length) return false;
  return timingSafeEqual(leftBytes, rightBytes);
}

export function authorizationToken(request) {
  const header = request.headers.authorization;
  if (typeof header !== "string" || !header.startsWith("Bearer ")) return undefined;
  const token = header.slice("Bearer ".length).trim();
  return token || undefined;
}

export function authorized(request, expectedToken) {
  const provided = authorizationToken(request);
  return Boolean(provided && expectedToken && constantTimeEqual(provided, expectedToken));
}

function requestPath(request) {
  return new URL(request.url ?? "/", "http://127.0.0.1").pathname;
}

async function readBody(request, maximumBytes) {
  const contentLength = request.headers["content-length"];
  if (contentLength !== undefined && Number(contentLength) > maximumBytes) {
    request.resume();
    throw Object.assign(new Error("request body too large"), { statusCode: 413 });
  }

  const chunks = [];
  let size = 0;
  for await (const chunk of request) {
    size += chunk.length;
    if (size > maximumBytes) {
      throw Object.assign(new Error("request body too large"), { statusCode: 413 });
    }
    chunks.push(chunk);
  }
  return Buffer.concat(chunks).toString("utf8");
}

function parseEmptyJsonBody(body) {
  if (!body.trim()) return {};
  let parsed;
  try {
    parsed = JSON.parse(body);
  } catch {
    throw Object.assign(new Error("request body must be an empty JSON object"), {
      statusCode: 400,
    });
  }
  if (
    !parsed ||
    typeof parsed !== "object" ||
    Array.isArray(parsed) ||
    Object.keys(parsed).length > 0
  ) {
    throw Object.assign(new Error("recovery accepts no parameters"), { statusCode: 400 });
  }
  return parsed;
}

function requestDigest(operationId, before) {
  return createHash("sha256")
    .update(
      JSON.stringify({
        schema: HOST_RECOVERY_SCHEMA,
        action: RECOVERY_ACTION,
        operationId,
        before,
      }),
    )
    .digest("hex");
}

function sleep(milliseconds) {
  return new Promise((resolvePromise) => setTimeout(resolvePromise, milliseconds));
}

function collectStream(stream, maximumBytes) {
  if (!stream) return Promise.resolve("");
  return new Promise((resolvePromise) => {
    const chunks = [];
    let size = 0;
    stream.on("data", (chunk) => {
      if (size >= maximumBytes) return;
      const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk));
      const remaining = maximumBytes - size;
      const bounded = buffer.subarray(0, remaining);
      chunks.push(bounded);
      size += bounded.length;
    });
    stream.on("end", () => resolvePromise(Buffer.concat(chunks).toString("utf8")));
    stream.on("error", () => resolvePromise(""));
  });
}

/**
 * Execute a fixed executable with argv, never through a shell.  This helper
 * is exported so the contract tests can prove the recovery boundary does not
 * accept caller-provided command text.
 */
export function executeFixedCommand(
  executable,
  args,
  {
    cwd,
    env,
    timeoutMs = DEFAULT_COMMAND_TIMEOUT_MS,
    spawnImpl = spawn,
    maxOutputBytes = 256 * 1024,
  } = {},
) {
  return new Promise((resolvePromise) => {
    let settled = false;
    let timedOut = false;
    let timer;
    let child;
    try {
      child = spawnImpl(executable, args, {
        cwd,
        env,
        stdio: ["ignore", "pipe", "pipe"],
      });
    } catch (error) {
      resolvePromise({
        ok: false,
        code: null,
        signal: null,
        stdout: "",
        stderr: "",
        error: String(error),
      });
      return;
    }

    const stdoutPromise = collectStream(child.stdout, maxOutputBytes);
    const stderrPromise = collectStream(child.stderr, maxOutputBytes);
    const finish = async (result) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolvePromise({
        ...result,
        stdout: await stdoutPromise,
        stderr: await stderrPromise,
      });
    };

    timer = setTimeout(() => {
      timedOut = true;
      child.kill?.("SIGTERM");
      void finish({
        ok: false,
        code: null,
        signal: "SIGTERM",
        timedOut: true,
        error: "command timed out",
      });
    }, timeoutMs);

    child.once?.("error", (error) => {
      void finish({ ok: false, code: null, signal: null, error: String(error) });
    });
    child.once?.("exit", (code, signal) => {
      void finish({ ok: !timedOut && code === 0, code, signal, timedOut });
    });
  });
}

export function recoveryLaunchSpec(repositoryRoot) {
  const environment = {
    HSM_AGENTCHAT_STAY_RESIDENT: "0",
    // Do not spend the bounded recovery window compiling an already-installed
    // local runtime. If the binary is absent, the normal build path remains
    // available and reports the real first-time setup failure.
    HSM_AGENTCHAT_WAIT_SECS: "180",
  };
  if (existsSync(join(repositoryRoot, "target", "debug", "hsm_console"))) {
    environment.HSM_COMPANY_OS_SKIP_BUILD = "1";
  }
  return {
    executable: "bash",
    args: [join(repositoryRoot, "scripts", "company-os-agentchat.sh"), "--no-open"],
    environment,
  };
}

function launcherLockOwnerPath(apiPort, environment = process.env) {
  const authHome =
    environment.HSM_COMPANY_OS_AUTH_HOME?.trim() ||
    environment.HSMII_HOME?.trim() ||
    join(homedir(), ".hsmii");
  return join(authHome, `company-os-${apiPort}.launcher.lock`, "owner.pid");
}

function processIsAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error?.code === "EPERM";
  }
}

/**
 * Check for the canonical launcher that may already be compiling/starting.
 * The launcher has its own singleton lock, so starting another copy would
 * turn a recoverable in-progress startup into a false failure.  The PID is
 * trusted only after `ps` confirms the fixed repository launcher command; a
 * reused PID is never enough on its own.
 */
export async function inspectLauncherOwner({
  repositoryRoot,
  apiPort,
  environment = process.env,
  spawnImpl = spawn,
} = {}) {
  const ownerPath = launcherLockOwnerPath(apiPort, environment);
  let ownerPid;
  try {
    ownerPid = Number.parseInt((await readFile(ownerPath, "utf8")).trim(), 10);
  } catch {
    return { active: false, pid: null, repo_owned: false, lock_path: ownerPath };
  }
  if (!Number.isSafeInteger(ownerPid) || ownerPid <= 0 || !processIsAlive(ownerPid)) {
    return { active: false, pid: ownerPid, repo_owned: false, lock_path: ownerPath };
  }

  const command = await executeFixedCommand("ps", ["-p", String(ownerPid), "-o", "command="], {
    timeoutMs: DEFAULT_COMMAND_TIMEOUT_MS,
    spawnImpl,
    env: environment,
    maxOutputBytes: 8 * 1024,
  });
  const expectedLauncher = join(repositoryRoot, "scripts", "company-os-up.sh");
  const repoOwned = command.ok && command.stdout.includes(expectedLauncher);
  return {
    active: repoOwned,
    pid: ownerPid,
    repo_owned: repoOwned,
    lock_path: ownerPath,
  };
}

function spawnRecoverySupervisor({
  repositoryRoot,
  logPath,
  spawnImpl = spawn,
  env = process.env,
}) {
  const launcher = recoveryLaunchSpec(repositoryRoot);
  let logDescriptor;
  try {
    mkdirSync(dirname(logPath), { recursive: true, mode: 0o700 });
    logDescriptor = openSync(logPath, "a", 0o600);
    chmodSync(logPath, 0o600);
  } catch (error) {
    return { ok: false, error: `could not open recovery log: ${String(error)}` };
  }

  const childEnvironment = { ...env };
  // Recovery must start the complete product path.  In particular, never
  // inherit the old diagnostic escape hatch that skips the Next proxy.
  delete childEnvironment.HSM_COMPANY_OS_SKIP_NEXT;
  delete childEnvironment.HSM_COMPANY_OS_SKIP_CONSOLE;
  delete childEnvironment.HSM_AGENTCHAT_STACK_COMMAND;
  delete childEnvironment.HSM_AGENTCHAT_FORCE_RESTART;
  delete childEnvironment.HSM_AGENTCHAT_OPEN_PATH;
  delete childEnvironment.HSM_AGENTCHAT_STACK_LOG;
  childEnvironment.HSM_AGENTCHAT_STAY_RESIDENT = launcher.environment.HSM_AGENTCHAT_STAY_RESIDENT;
  childEnvironment.HSM_AGENTCHAT_WAIT_SECS = launcher.environment.HSM_AGENTCHAT_WAIT_SECS;
  if (launcher.environment.HSM_COMPANY_OS_SKIP_BUILD === "1") {
    childEnvironment.HSM_COMPANY_OS_SKIP_BUILD = "1";
  }
  childEnvironment.HSM_AGENTCHAT_STACK_LOG = logPath;

  let child;
  try {
    child = spawnImpl(launcher.executable, launcher.args, {
      cwd: repositoryRoot,
      env: childEnvironment,
      detached: true,
      stdio: ["ignore", logDescriptor, logDescriptor],
    });
  } catch (error) {
    closeSync(logDescriptor);
    return { ok: false, error: `could not start Company OS: ${String(error)}` };
  }
  closeSync(logDescriptor);
  child.unref?.();

  const state = { exited: false, code: null, signal: null, error: null };
  child.once?.("error", (error) => {
    state.exited = true;
    state.error = String(error);
  });
  child.once?.("exit", (code, signal) => {
    state.exited = true;
    state.code = code;
    state.signal = signal;
  });

  return { ok: true, pid: typeof child.pid === "number" ? child.pid : null, logPath, state };
}

function normalizeProbe(result, url) {
  return {
    url,
    ok: Boolean(result?.ok),
    status: Number.isInteger(result?.status) ? result.status : null,
  };
}

export function createHostRecoveryController({
  repositoryRoot = DEFAULT_REPOSITORY_ROOT,
  consolePort = DEFAULT_CONSOLE_PORT,
  apiPort = DEFAULT_API_PORT,
  recoveryPort = DEFAULT_RECOVERY_PORT,
  operatorSecret,
  fetchImpl = globalThis.fetch,
  spawnImpl = spawn,
  startTimeoutMs = DEFAULT_START_TIMEOUT_MS,
  probeTimeoutMs = DEFAULT_PROBE_TIMEOUT_MS,
  pollIntervalMs = DEFAULT_POLL_INTERVAL_MS,
  logPath = join(tmpdir(), "hsm-company-os-host-recovery-up.log"),
  environment = process.env,
  serveRepair = true,
  serveStatusImpl,
  launcherOwnerImpl,
} = {}) {
  if (typeof fetchImpl !== "function") {
    throw new Error("Company OS host recovery requires a fetch implementation");
  }

  const localOrigin = `http://127.0.0.1:${consolePort}`;
  const expectedServe = {
    [consolePort]: `http://127.0.0.1:${consolePort}`,
    [apiPort]: `http://127.0.0.1:${apiPort}`,
    [recoveryPort]: `http://127.0.0.1:${recoveryPort}`,
  };
  let activeRecovery;

  async function probeUrl(url) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), probeTimeoutMs);
    try {
      const response = await fetchImpl(url, {
        method: "GET",
        signal: controller.signal,
        ...(operatorSecret ? { headers: { authorization: `Bearer ${operatorSecret}` } } : {}),
      });
      return normalizeProbe(response, url);
    } catch {
      return { url, ok: false, status: null };
    } finally {
      clearTimeout(timer);
    }
  }

  async function localStatus() {
    const [api, workspace] = await Promise.all([
      probeUrl(`${localOrigin}/api/company/health`),
      probeUrl(`${localOrigin}/api/agent-chat-runtime`),
    ]);
    return {
      api,
      workspace,
      healthy: api.ok && workspace.ok,
    };
  }

  async function inspectServeStatus() {
    const result = await executeFixedCommand("tailscale", ["serve", "status", "--json"], {
      timeoutMs: DEFAULT_COMMAND_TIMEOUT_MS,
      spawnImpl,
      env: environment,
      maxOutputBytes: 512 * 1024,
    });
    if (!result.ok) {
      return {
        available: false,
        configured: false,
        ports: [],
        error: result.timedOut ? "tailscale_status_timeout" : "tailscale_status_unavailable",
      };
    }
    try {
      const parsed = JSON.parse(result.stdout);
      const ports = Object.entries(expectedServe)
        .filter(([port, target]) => {
          const hostSuffix = `:${port}`;
          return Object.entries(parsed.Web ?? {}).some(([host, value]) => {
            if (!host.endsWith(hostSuffix)) return false;
            return value?.Handlers?.["/"]?.Proxy === target;
          });
        })
        .map(([port]) => Number(port));
      return {
        available: true,
        configured: ports.length === Object.keys(expectedServe).length,
        ports,
      };
    } catch {
      return { available: false, configured: false, ports: [], error: "tailscale_status_invalid" };
    }
  }

  const serveStatus = serveStatusImpl ?? inspectServeStatus;
  const launcherOwner =
    launcherOwnerImpl ??
    (() =>
      inspectLauncherOwner({
        repositoryRoot,
        apiPort,
        environment,
        spawnImpl,
      }));

  async function repairServe(before) {
    if (!serveRepair || (before.available && before.configured))
      return { before, after: before, repairedPorts: [] };

    const repairedPorts = [];
    const initialPorts = new Set(before.ports);
    // The recovery endpoint itself is reachable only when its 3070 handler is
    // already configured. Repair the application handlers here; adding the
    // recovery handler is a one-time installation/admin action and cannot be
    // made reachable by this request if it is missing.
    for (const [port, target] of Object.entries(expectedServe).filter(
      ([port]) => Number(port) !== recoveryPort,
    )) {
      if (initialPorts.has(Number(port))) continue;
      const result = await executeFixedCommand(
        "tailscale",
        ["serve", "--yes", "--bg", `--https=${port}`, target],
        { timeoutMs: DEFAULT_COMMAND_TIMEOUT_MS, spawnImpl, env: environment },
      );
      if (result.ok) repairedPorts.push(Number(port));
    }
    const after = await serveStatus();
    return { before, after, repairedPorts };
  }

  async function recover() {
    if (activeRecovery) {
      return {
        status: "in_progress",
        operation_id: activeRecovery.operationId,
        schema: HOST_RECOVERY_SCHEMA,
        action: RECOVERY_ACTION,
      };
    }

    const operationId = randomUUID();
    const before = await localStatus();
    const serveBefore = await serveStatus();

    const recoveryPromise = (async () => {
      const repairedServe = await repairServe(serveBefore);
      if (before.healthy) {
        const tailnetReady = !serveRepair || repairedServe.after.configured;
        const status = !tailnetReady
          ? "failed"
          : repairedServe.repairedPorts.length
            ? "recovered"
            : "already_healthy";
        return {
          status,
          operation_id: operationId,
          schema: HOST_RECOVERY_SCHEMA,
          action: RECOVERY_ACTION,
          error: tailnetReady ? undefined : "tailscale_serve_not_configured",
          local: { before, after: before },
          tailnet: {
            before: serveBefore,
            after: repairedServe.after,
            repaired_ports: repairedServe.repairedPorts,
          },
          verification: {
            local_console: true,
            agent_chat: true,
            request_digest: requestDigest(operationId, before),
          },
        };
      }

      // A previous canonical launcher may still be compiling or bringing up
      // the stack.  Its singleton lock makes a second launcher fail even
      // though the first one is the correct recovery process.  Wait for that
      // fixed, repo-owned process before attempting a new start.
      const existingLauncher = await launcherOwner();
      if (existingLauncher.active) {
        const deadline = Date.now() + startTimeoutMs;
        let after = await localStatus();
        while (!after.healthy && Date.now() < deadline) {
          if (!(await launcherOwner()).active) break;
          await sleep(pollIntervalMs);
          after = await localStatus();
        }
        const launcherRunning = (await launcherOwner()).active;
        if (after.healthy || launcherRunning) {
          const finalServe = await serveStatus();
          const verified = after.healthy;
          return {
            status: verified ? "recovered" : "in_progress",
            operation_id: operationId,
            schema: HOST_RECOVERY_SCHEMA,
            action: RECOVERY_ACTION,
            local: { before, after },
            tailnet: {
              before: serveBefore,
              after: finalServe,
              repaired_ports: repairedServe.repairedPorts,
            },
            verification: {
              local_console: after.api.ok,
              agent_chat: after.workspace.ok,
              request_digest: requestDigest(operationId, before),
            },
            process: {
              pid: existingLauncher.pid,
              existing: true,
              exited: !launcherRunning,
              log_available: true,
            },
          };
        }
      }

      const started = spawnRecoverySupervisor({
        repositoryRoot,
        logPath,
        spawnImpl,
        env: environment,
      });
      if (!started.ok) {
        return {
          status: "failed",
          operation_id: operationId,
          schema: HOST_RECOVERY_SCHEMA,
          action: RECOVERY_ACTION,
          error: "company_os_start_failed",
          local: { before, after: await localStatus() },
          tailnet: {
            before: serveBefore,
            after: repairedServe.after,
            repaired_ports: repairedServe.repairedPorts,
          },
          verification: {
            local_console: false,
            agent_chat: false,
            request_digest: requestDigest(operationId, before),
          },
        };
      }

      const deadline = Date.now() + startTimeoutMs;
      let after = await localStatus();
      while (!after.healthy && Date.now() < deadline) {
        if (started.state.exited) break;
        await sleep(pollIntervalMs);
        after = await localStatus();
      }
      const finalServe = await serveStatus();
      const verified = after.healthy;
      return {
        status: verified ? "recovered" : started.state.exited ? "failed" : "in_progress",
        operation_id: operationId,
        schema: HOST_RECOVERY_SCHEMA,
        action: RECOVERY_ACTION,
        local: { before, after },
        tailnet: {
          before: serveBefore,
          after: finalServe,
          repaired_ports: repairedServe.repairedPorts,
        },
        verification: {
          local_console: after.api.ok,
          agent_chat: after.workspace.ok,
          request_digest: requestDigest(operationId, before),
        },
        process: {
          pid: started.pid,
          exited: started.state.exited,
          exit_code: started.state.code,
          exit_signal: started.state.signal,
          log_available: true,
        },
      };
    })();

    activeRecovery = { operationId, promise: recoveryPromise };
    try {
      return await recoveryPromise;
    } finally {
      activeRecovery = undefined;
    }
  }

  return {
    localStatus,
    serveStatus,
    recover,
    expectedServe,
  };
}

export function capabilityDocument({ recoveryPort = DEFAULT_RECOVERY_PORT } = {}) {
  return {
    schema: HOST_RECOVERY_SCHEMA,
    service: "company-os-host-recovery",
    version: "1.0.0",
    purpose: "Recover the local Company OS host when the Console proxy is unavailable.",
    status_endpoint: "/status",
    actions: [
      {
        name: RECOVERY_ACTION,
        method: "POST",
        path: "/recover",
        authentication: "Bearer token configured for the recovery service",
        input_schema: { type: "object", additionalProperties: false },
        effect: "fixed local recovery; no caller-supplied command or arguments",
        operator_equivalent:
          "HSM_AGENTCHAT_STAY_RESIDENT=0 bash scripts/company-os-agentchat.sh --no-open",
        verification: "local Console health and AgentChat runtime health",
      },
    ],
    default_port: recoveryPort,
  };
}

export function createHostRecoveryServer({
  token,
  controller,
  recoveryPort = DEFAULT_RECOVERY_PORT,
  maxBodyBytes = DEFAULT_MAX_BODY_BYTES,
} = {}) {
  if (!controller) throw new Error("host recovery controller is required");

  return createServer(async (request, response) => {
    const path = requestPath(request);
    try {
      if (request.method === "GET" && (path === "/" || path === "/capabilities")) {
        jsonResponse(response, 200, capabilityDocument({ recoveryPort }));
        return;
      }
      if (request.method === "GET" && path === "/healthz") {
        jsonResponse(response, 200, {
          ok: true,
          schema: HOST_RECOVERY_SCHEMA,
          service: "company-os-host-recovery",
        });
        return;
      }
      if (request.method === "GET" && path === "/status") {
        const [local, tailnet] = await Promise.all([
          controller.localStatus(),
          controller.serveStatus(),
        ]);
        jsonResponse(response, 200, {
          schema: HOST_RECOVERY_SCHEMA,
          service: "company-os-host-recovery",
          local,
          tailnet,
          recoverable: true,
        });
        return;
      }
      if (request.method === "POST" && path === "/recover") {
        if (!authorized(request, token)) {
          jsonResponse(response, 401, { error: "recovery_authorization_required" });
          return;
        }
        parseEmptyJsonBody(await readBody(request, maxBodyBytes));
        const result = await controller.recover();
        const status =
          result.status === "recovered" || result.status === "already_healthy"
            ? 200
            : result.status === "in_progress"
              ? 202
              : 502;
        jsonResponse(response, status, result);
        return;
      }
      textResponse(response, 404, "not found\n");
    } catch (error) {
      const status = Number.isInteger(error?.statusCode) ? error.statusCode : 500;
      jsonResponse(response, status, {
        error: status === 500 ? "host_recovery_internal_error" : error.message,
      });
    }
  });
}

async function loadToken(tokenFile) {
  try {
    const metadata = await stat(tokenFile);
    if ((metadata.mode & 0o077) !== 0) {
      throw new Error(`recovery token file must be owner-only: ${tokenFile}`);
    }
    const token = (await readFile(tokenFile, "utf8")).trim();
    if (!token) throw new Error(`recovery token file is empty: ${tokenFile}`);
    return token;
  } catch (error) {
    process.stderr.write(`company-os-host-recovery: ${String(error)}\n`);
    return undefined;
  }
}

export async function startFromEnvironment() {
  const repositoryRoot = resolve(
    process.env.HSM_COMPANY_OS_RECOVERY_REPO ?? DEFAULT_REPOSITORY_ROOT,
  );
  const recoveryPort = configuredPort(
    process.env.HSM_COMPANY_OS_RECOVERY_PORT,
    DEFAULT_RECOVERY_PORT,
  );
  const consolePort = configuredPort(process.env.HSM_COMPANY_CONSOLE_PORT, DEFAULT_CONSOLE_PORT);
  const apiPort = configuredPort(process.env.HSM_CONSOLE_PORT, DEFAULT_API_PORT);
  const tokenFile = process.env.HSM_COMPANY_OS_RECOVERY_TOKEN_FILE ?? DEFAULT_TOKEN_FILE;
  const token = await loadToken(tokenFile);
  const authHome =
    process.env.HSM_COMPANY_OS_AUTH_HOME?.trim() ||
    process.env.HSMII_HOME?.trim() ||
    join(homedir(), ".hsmii");
  const operatorSecret =
    (process.env.OPERATOR_SECRET || process.env.HSM_OPERATOR_SECRET)?.trim() ||
    (await loadToken(
      process.env.HSM_OPERATOR_SECRET_FILE ?? join(authHome, "company-os-operator.secret"),
    ));
  const controller = createHostRecoveryController({
    repositoryRoot,
    recoveryPort,
    consolePort,
    apiPort,
    operatorSecret,
    startTimeoutMs: positiveInteger(
      process.env.HSM_COMPANY_OS_RECOVERY_START_TIMEOUT_MS,
      DEFAULT_START_TIMEOUT_MS,
    ),
    pollIntervalMs: positiveInteger(
      process.env.HSM_COMPANY_OS_RECOVERY_POLL_INTERVAL_MS,
      DEFAULT_POLL_INTERVAL_MS,
    ),
    logPath:
      process.env.HSM_COMPANY_OS_RECOVERY_LOG ??
      join(tmpdir(), "hsm-company-os-host-recovery-up.log"),
    serveRepair: process.env.HSM_COMPANY_OS_RECOVERY_REPAIR_SERVE !== "0",
  });
  const server = createHostRecoveryServer({ token, controller, recoveryPort });
  server.listen(recoveryPort, "127.0.0.1", () => {
    process.stderr.write(`company-os-host-recovery: listening on 127.0.0.1:${recoveryPort}\n`);
  });
  const shutdown = () => server.close(() => process.exit(0));
  process.once("SIGTERM", shutdown);
  process.once("SIGINT", shutdown);
  return server;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  startFromEnvironment().catch((error) => {
    process.stderr.write(`company-os-host-recovery: ${String(error)}\n`);
    process.exitCode = 1;
  });
}
