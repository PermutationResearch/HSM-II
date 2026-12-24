#!/usr/bin/env node

import { randomUUID } from "node:crypto";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport } from "@modelcontextprotocol/sdk/client/stdio.js";
import {
  modelAuthorityFromActiveResponse,
  validateFiveLoopArtifact,
} from "./five-loop-artifact.mjs";

const serviceRoot = resolve(import.meta.dirname, "..");
const repoRoot = resolve(serviceRoot, "../..");
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

function parseBinding(path) {
  if (!existsSync(path)) return {};
  return Object.fromEntries(
    readFileSync(path, "utf8")
      .split(/\r?\n/)
      .map((line) => /^([A-Z][A-Z0-9_]*)=(.*)$/.exec(line.trim()))
      .filter(Boolean)
      .map((match) => [match[1], match[2].trim()]),
  );
}

function required(value, name) {
  if (!value) throw new Error(`${name} is required`);
  return value;
}

function safeFailureMessage(error) {
  return String(error instanceof Error ? error.message : error)
    .replace(
      /(authorization|bearer|principal[ _-]?token|api[ _-]?key|password|secret)\s*[:=]\s*\S+/gi,
      "$1=[redacted]",
    )
    .replace(/[A-Za-z0-9_-]{64,}/g, "[redacted-long-value]")
    .slice(0, 1_000);
}

function boundValue(envValue, bindingValue, name) {
  if (envValue && bindingValue && envValue !== bindingValue) {
    throw new Error(`${name} disagrees with the canonical Beads binding`);
  }
  return required(envValue || bindingValue, name);
}

// Every check is classified so a failing preflight distinguishes the two gates
// that block this proof for entirely different reasons: an `operator_authorization`
// is a decision only a human may make, while an `environment` gap is provisioning
// anyone may complete. Remediation text names variables, files, and commands only
// — never a bound value, because this report is quoted into the ledger.
const PREFLIGHT_GATES = {
  isolated_runtime: {
    gate: "operator_authorization",
    remediation:
      "Operator sets HSM_FIVE_LOOP_ISOLATED_RUNTIME=1, asserting the proof is bound to a disposable database and company tenant.",
  },
  mutation_authorization: {
    gate: "operator_authorization",
    remediation:
      "Operator sets HSM_FIVE_LOOP_ALLOW_MUTATION=1 to authorize creating governed proof Beads and tasks.",
  },
  process_kill_authorization: {
    gate: "operator_authorization",
    remediation:
      "Operator sets HSM_FIVE_LOOP_ALLOW_PROCESS_KILL=1 to authorize the controlled hsm_console and outbox sidecar kills.",
  },
  scope_binding: {
    gate: "environment",
    remediation:
      "Export HSM_FIVE_LOOP_SCOPE_LABEL as a unique mcp-five-loop-proof-scope-<8-24 chars of [a-z0-9-]> label before starting the runtime, and do not disagree with HSM_BR_BV_PROJECTION_SCOPE_LABEL in the binding file.",
  },
  checkpoint_directory: {
    gate: "environment",
    remediation: "Create the directory named by HSM_HARNESS_CHECKPOINT_DIR and export that path.",
  },
  tool_checkpoint_directory: {
    gate: "environment",
    remediation:
      "Create the directory named by HSM_HARNESS_TOOL_CHECKPOINT_DIR and export that path. This is a DIFFERENT variable from HSM_HARNESS_CHECKPOINT_DIR: without it every mutating worker tool is refused with 'required mutation evidence store HSM_HARNESS_TOOL_CHECKPOINT_DIR is unset or blank', so the proof task can never complete.",
  },
  company_binding: {
    gate: "environment",
    remediation:
      "Bind HSM_COMPANY_ID to the proof tenant UUID via the environment or the HSM_BR_BV_BINDING_FILE, with no disagreement between them.",
  },
  principal_binding: {
    gate: "environment",
    remediation:
      "Bind HSM_PRINCIPAL_TOKEN for the proof tenant via the environment or the HSM_BR_BV_BINDING_FILE, with no disagreement between them.",
  },
  executor_binding: {
    gate: "environment",
    remediation:
      "Bind HSM_BEADS_OUTBOX_EXECUTOR_TOKEN for the proof tenant via the environment or the HSM_BR_BV_BINDING_FILE, with no disagreement between them.",
  },
  canonical_bearer: {
    gate: "environment",
    remediation:
      "Provide the canonical Company OS bearer as HSM_COMPANY_API_BEARER_TOKEN, or write it to the file named by HSM_COMPANY_API_BEARER_FILE (default company-os-api.bearer under the auth home).",
  },
  sidecar_pid_files: {
    gate: "environment",
    remediation:
      "Start the isolated stack with scripts/company-os-up.sh under the proof HSM_COMPANY_OS_AUTH_HOME so the Beads projection and outbox sidecars are live and their PID files current.",
  },
  loopback_api: {
    gate: "environment",
    remediation:
      "Point HSM_COMPANY_API_BASE at a loopback origin (127.0.0.1, localhost, or ::1); the proof refuses a non-loopback runtime.",
  },
};

function preflightReport() {
  const checks = [];
  const add = (name, ok) => {
    const classification = PREFLIGHT_GATES[name] ?? { gate: "environment", remediation: "" };
    const passed = Boolean(ok);
    checks.push({
      name,
      ok: passed,
      gate: classification.gate,
      // A satisfied check carries no instruction, so the report reads as a
      // to-do list rather than a wall of text that hides what is left.
      ...(passed ? {} : { remediation: classification.remediation }),
    });
  };
  const bindingPath = resolve(repoRoot, process.env.HSM_BR_BV_BINDING_FILE || ".env.br-bv.local");
  const binding = parseBinding(bindingPath);
  const bound = (name, bindingName = name) => {
    const envValue = process.env[name]?.trim() || "";
    const bindingValue = binding[bindingName]?.trim() || "";
    return {
      value: envValue || bindingValue,
      matches: !envValue || !bindingValue || envValue === bindingValue,
    };
  };

  add("isolated_runtime", process.env.HSM_FIVE_LOOP_ISOLATED_RUNTIME === "1");
  add("mutation_authorization", process.env.HSM_FIVE_LOOP_ALLOW_MUTATION === "1");
  add("process_kill_authorization", process.env.HSM_FIVE_LOOP_ALLOW_PROCESS_KILL === "1");

  const scope = bound("HSM_FIVE_LOOP_SCOPE_LABEL", "HSM_BR_BV_PROJECTION_SCOPE_LABEL");
  add(
    "scope_binding",
    scope.matches && /^mcp-five-loop-proof-scope-[a-z0-9-]{8,24}$/.test(scope.value),
  );

  const checkpointDir = process.env.HSM_HARNESS_CHECKPOINT_DIR?.trim() || "";
  add("checkpoint_directory", checkpointDir.length > 0 && existsSync(checkpointDir));

  // The mutation evidence store is a separate directory from the harness
  // checkpoint dir above, and checking only the latter is how a lane reaches
  // ready=true while every mutating worker tool — bash included — is refused.
  // A proof whose task body is "run the shell command sleep 90" then cannot
  // possibly complete, and the failure surfaces as an unexplained timeout.
  const toolCheckpointDir = process.env.HSM_HARNESS_TOOL_CHECKPOINT_DIR?.trim() || "";
  add("tool_checkpoint_directory", toolCheckpointDir.length > 0 && existsSync(toolCheckpointDir));

  const company = bound("HSM_COMPANY_ID");
  add("company_binding", company.matches && UUID_RE.test(company.value));
  const principal = bound("HSM_PRINCIPAL_TOKEN");
  add("principal_binding", principal.matches && principal.value.length > 0);
  const executor = bound("HSM_BEADS_OUTBOX_EXECUTOR_TOKEN");
  add("executor_binding", executor.matches && executor.value.length > 0);

  const authHome =
    process.env.HSM_COMPANY_OS_AUTH_HOME || process.env.HSMII_HOME || resolve(homedir(), ".hsmii");
  const bearerPath =
    process.env.HSM_COMPANY_API_BEARER_FILE || resolve(authHome, "company-os-api.bearer");
  let bearerAvailable = Boolean(process.env.HSM_COMPANY_API_BEARER_TOKEN?.trim());
  if (!bearerAvailable && existsSync(bearerPath)) {
    try {
      bearerAvailable = readFileSync(bearerPath, "utf8").trim().length > 0;
    } catch {
      bearerAvailable = false;
    }
  }
  add("canonical_bearer", bearerAvailable);

  const projectionPidFile =
    process.env.HSM_BEADS_PROJECTION_PID_FILE || resolve(authHome, "beads-projection-sync.pid");
  const outboxPidFile =
    process.env.HSM_BEADS_OUTBOX_PID_FILE || resolve(authHome, "beads-outbox-worker.pid");
  const projectionPid = readPid(projectionPidFile);
  const outboxPid = readPid(outboxPidFile);
  add(
    "sidecar_pid_files",
    Boolean(projectionPid && pidAlive(projectionPid) && outboxPid && pidAlive(outboxPid)),
  );

  let loopbackApi = false;
  try {
    const apiUrl = new URL(
      (
        process.env.HSM_COMPANY_API_BASE ||
        process.env.HSM_CONSOLE_URL ||
        "http://127.0.0.1:3847"
      ).replace(/\/+$/, ""),
    );
    loopbackApi = ["127.0.0.1", "localhost", "::1"].includes(apiUrl.hostname);
  } catch {
    loopbackApi = false;
  }
  add("loopback_api", loopbackApi);

  const blocking = checks.filter((check) => !check.ok);
  return {
    schema: "company_os.mcp_five_loop_preflight.v1",
    ready: checks.every((check) => check.ok),
    // Named up front so a status report says which of the two gates is actually
    // holding the proof, instead of repeating an undifferentiated count.
    blocking_operator_authorizations: blocking
      .filter((check) => check.gate === "operator_authorization")
      .map((check) => check.name),
    blocking_environment: blocking
      .filter((check) => check.gate === "environment")
      .map((check) => check.name),
    checks,
  };
}

function usage() {
  return [
    "Usage: five-loop-proof.mjs [--preflight]",
    "",
    "--preflight  Read environment and binding readiness without connecting, mutating, or killing a process.",
    "             The real proof still requires all explicit isolation, mutation, and process-kill gates.",
  ].join("\n");
}

function command(commandName, args, env, timeout = 120_000) {
  const result = spawnSync(commandName, args, {
    cwd: repoRoot,
    env,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    timeout,
  });
  if (result.status !== 0) {
    throw new Error(
      `${commandName} ${args.join(" ")} failed (${result.status}): ${(result.stderr || result.stdout || result.error || "").toString().trim()}`,
    );
  }
  return result.stdout.trim();
}

function parseIssue(stdout) {
  const payload = JSON.parse(stdout);
  const issue = Array.isArray(payload) ? payload[0] : (payload?.issue ?? payload);
  if (!issue?.id) throw new Error("governed Beads creation returned no issue id");
  return issue;
}

function delay(ms) {
  return new Promise((resolveDelay) => setTimeout(resolveDelay, ms));
}

async function waitFor(label, probe, { timeoutMs, intervalMs = 1_000 }) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      const value = await probe();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    await delay(intervalMs);
  }
  throw new Error(`timed out waiting for ${label}${lastError ? `: ${lastError.message}` : ""}`);
}

function readPid(path) {
  const value = existsSync(path) ? readFileSync(path, "utf8").trim() : "";
  const pid = Number(value);
  return Number.isSafeInteger(pid) && pid > 1 ? pid : null;
}

function pidAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function toolPayload(result) {
  const text = result?.content?.find((entry) => entry.type === "text")?.text;
  const payload = text ? JSON.parse(text) : null;
  if (result?.isError) throw new Error(payload?.message || payload?.error || "MCP tool failed");
  return payload;
}

async function run() {
  if (process.env.HSM_FIVE_LOOP_ISOLATED_RUNTIME !== "1") {
    throw new Error(
      "set HSM_FIVE_LOOP_ISOLATED_RUNTIME=1 only after binding the proof to an isolated database/company runtime",
    );
  }
  if (process.env.HSM_FIVE_LOOP_ALLOW_MUTATION !== "1") {
    throw new Error("set HSM_FIVE_LOOP_ALLOW_MUTATION=1 to create isolated proof Beads/tasks");
  }
  if (process.env.HSM_FIVE_LOOP_ALLOW_PROCESS_KILL !== "1") {
    throw new Error(
      "set HSM_FIVE_LOOP_ALLOW_PROCESS_KILL=1 to authorize the controlled hsm_console crash",
    );
  }
  const scopeLabel = boundValue(
    process.env.HSM_FIVE_LOOP_SCOPE_LABEL,
    process.env.HSM_BR_BV_PROJECTION_SCOPE_LABEL,
    "HSM_FIVE_LOOP_SCOPE_LABEL",
  );
  if (!/^mcp-five-loop-proof-scope-[a-z0-9-]{8,24}$/.test(scopeLabel)) {
    throw new Error(
      "HSM_FIVE_LOOP_SCOPE_LABEL must be a unique mcp-five-loop-proof-scope-* label supplied before runtime startup",
    );
  }
  const checkpointDir = required(
    process.env.HSM_HARNESS_CHECKPOINT_DIR?.trim(),
    "HSM_HARNESS_CHECKPOINT_DIR",
  );
  if (!existsSync(checkpointDir)) {
    throw new Error(`HSM_HARNESS_CHECKPOINT_DIR does not exist: ${checkpointDir}`);
  }
  const binding = parseBinding(
    resolve(repoRoot, process.env.HSM_BR_BV_BINDING_FILE || ".env.br-bv.local"),
  );
  const authHome =
    process.env.HSM_COMPANY_OS_AUTH_HOME || process.env.HSMII_HOME || resolve(homedir(), ".hsmii");
  const bearerPath =
    process.env.HSM_COMPANY_API_BEARER_FILE || resolve(authHome, "company-os-api.bearer");
  const companyId = boundValue(
    process.env.HSM_COMPANY_ID,
    binding.HSM_COMPANY_ID,
    "HSM_COMPANY_ID",
  );
  if (!UUID_RE.test(companyId)) throw new Error("HSM_COMPANY_ID must be a UUID");
  const principalToken = boundValue(
    process.env.HSM_PRINCIPAL_TOKEN,
    binding.HSM_PRINCIPAL_TOKEN,
    "HSM_PRINCIPAL_TOKEN",
  );
  const executorToken = boundValue(
    process.env.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN,
    binding.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN,
    "HSM_BEADS_OUTBOX_EXECUTOR_TOKEN",
  );
  if (
    !process.env.HSM_COMPANY_API_BEARER_TOKEN &&
    (!existsSync(bearerPath) || !readFileSync(bearerPath, "utf8").trim())
  ) {
    throw new Error(
      `canonical Company OS bearer is required: set HSM_COMPANY_API_BEARER_FILE or create ${bearerPath}`,
    );
  }
  const bearerToken = required(
    process.env.HSM_COMPANY_API_BEARER_TOKEN || readFileSync(bearerPath, "utf8").trim(),
    "HSM_COMPANY_API_BEARER_TOKEN",
  );
  const apiBase = (
    process.env.HSM_COMPANY_API_BASE ||
    process.env.HSM_CONSOLE_URL ||
    "http://127.0.0.1:3847"
  ).replace(/\/+$/, "");
  const apiUrl = new URL(apiBase);
  if (!["127.0.0.1", "localhost", "::1"].includes(apiUrl.hostname)) {
    throw new Error("five-loop crash proof is restricted to a loopback Company OS API");
  }
  const timeoutMs = Number(process.env.HSM_FIVE_LOOP_TIMEOUT_MS || 15 * 60_000);
  const soakMs = Number(process.env.HSM_FIVE_LOOP_SOAK_MS || 120_000);
  const pidFile = process.env.HSM_CONSOLE_PID_FILE || resolve(authHome, "hsm-console.pid");
  const projectionPidFile =
    process.env.HSM_BEADS_PROJECTION_PID_FILE || resolve(authHome, "beads-projection-sync.pid");
  const outboxPidFile =
    process.env.HSM_BEADS_OUTBOX_PID_FILE || resolve(authHome, "beads-outbox-worker.pid");
  const suffix = `${Date.now()}-${randomUUID().slice(0, 8)}`;
  const env = {
    ...process.env,
    HSM_COMPANY_ID: companyId,
    HSM_COMPANY_PRINCIPAL_COMPANY_ID: companyId,
    HSM_COMPANY_PRINCIPAL_TOKEN: principalToken,
    HSM_PRINCIPAL_TOKEN: principalToken,
    HSM_BEADS_OUTBOX_EXECUTOR_TOKEN: executorToken,
    HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID: companyId,
    // No person approves an enrollment in this isolated tenant, so its owner
    // token stands in for the worker's identity.
    HSM_BEADS_OUTBOX_EXECUTOR_PRINCIPAL_TOKEN: principalToken,
    HSM_CONSOLE_URL: apiBase,
    HSM_COMPANY_API_BASE: apiBase,
    HSM_COMPANY_API_BEARER_TOKEN: bearerToken,
    HSM_COMPANY_MCP_APPROVAL_MODE: "strict",
    HSM_COMPANY_TASK_ACTOR: "five-loop-proof",
    HSM_FIVE_LOOP_SCOPE_LABEL: scopeLabel,
    HSM_BR_BV_PROJECTION_SCOPE_LABEL: scopeLabel,
    HSM_HARNESS_CHECKPOINT_DIR: checkpointDir,
  };
  const apiRequest = async (
    method,
    path,
    body,
    idempotencyKey,
    requestPrincipalToken = principalToken,
  ) => {
    const headers = {
      Accept: "application/json",
      Authorization: `Bearer ${bearerToken}`,
      "Content-Type": "application/json",
      "x-hsm-principal-token": requestPrincipalToken,
      "x-hsm-principal-company-id": companyId,
      ...(idempotencyKey ? { "Idempotency-Key": idempotencyKey } : {}),
    };
    const response = await fetch(new URL(path, `${apiBase}/`), {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      redirect: "error",
      signal: AbortSignal.timeout(120_000),
    });
    const text = await response.text();
    const payload = text ? JSON.parse(text) : null;
    if (!response.ok) {
      throw new Error(`${method} ${path} failed (${response.status}): ${payload?.error || text}`);
    }
    return payload;
  };
  const evidence = {
    schema: "company_os.mcp_five_loop_proof.v1",
    proof_id: suffix,
    company_id: companyId,
    isolated_runtime: true,
    projection_scope_label: scopeLabel,
    started_at: new Date().toISOString(),
    fixture_setup: [],
    runtime_profile: {
      llm_provider: process.env.HSM_AGENT_CHAT_PROVIDER || null,
      llm_model: process.env.HSM_AGENT_CHAT_MODEL || process.env.OLLAMA_MODEL || null,
      retrieval_playbook_enabled: process.env.HSM_COMPANY_WORKER_RETRIEVAL_PLAYBOOK !== "0",
      supervisor_playbook_enabled: process.env.HSM_COMPANY_WORKER_SUPERVISOR_PLAYBOOK !== "0",
    },
    // Populated from the tenant's own active-model record before dispatch is
    // awaited. Unattended native execution refuses a company with no adopted
    // model, and a clean proof tenant cannot earn the eval evidence adoption
    // wants (hsm-ojr2) — so a lane that reaches dispatch was very likely
    // force-adopted, and the artifact has to say so rather than let a reader
    // assume otherwise.
    model_authority: null,
    automatic_claim_and_completion: null,
    crash_and_resume: null,
    approved_recovery: null,
    unattended_soak: null,
    beads_synchronization: null,
  };

  const transport = new StdioClientTransport({
    command: process.execPath,
    args: [resolve(serviceRoot, "dist/mcp-server.js")],
    env,
    stderr: "pipe",
  });
  const client = new Client({ name: "company-os-five-loop-proof", version: "1.0.0" });
  await client.connect(transport);
  const call = async (name, args = {}) =>
    toolPayload(await client.callTool({ name, arguments: args }));
  const listTasks = async () => {
    const tasks = [];
    for (let offset = 0; ; offset += 500) {
      const page = await call("company_os_list_tasks", {
        company_id: companyId,
        limit: 500,
        offset,
      });
      const rows = Array.isArray(page?.tasks) ? page.tasks : [];
      tasks.push(...rows);
      if (rows.length < 500) return tasks;
    }
  };
  const taskForBead = async (beadId) =>
    (await listTasks()).find((task) => task.title?.startsWith(`${beadId}:`));
  const projectionProofForBead = async (beadId, taskId) => {
    let cursor;
    do {
      const page = await call("company_os_list_beads_projection_proofs", {
        company_id: companyId,
        limit: 500,
        ...(cursor ? { cursor } : {}),
      });
      const proof = page?.proofs?.find(
        (candidate) => candidate.bead_id === beadId && candidate.task_id === taskId,
      );
      if (proof) return proof;
      cursor = page?.next_cursor || undefined;
    } while (cursor);
    return null;
  };
  const runsForTask = async (taskId) => {
    const page = await call("company_os_list_agent_runs", {
      company_id: companyId,
      task_id: taskId,
      limit: 200,
    });
    return Array.isArray(page?.runs) ? page.runs : [];
  };
  const recoveryReceiptForRun = async (taskId, runId) => {
    const page = await call("company_os_list_task_events", {
      company_id: companyId,
      task_id: taskId,
      limit: 2_000,
    });
    const events = Array.isArray(page?.events) ? page.events : [];
    const receipts = events.filter(
      (event) => event.event_type === "execution_recovered" && event.payload?.run_id === runId,
    );
    return receipts.length > 0 ? { count: receipts.length, latest: receipts.at(-1) } : null;
  };
  const ensureCleanProofTenant = async () => {
    const tasks = await listTasks();
    const correlationsEnvelope = await apiRequest(
      "GET",
      `/api/company/companies/${companyId}/beads/correlations?limit=1&offset=0`,
    );
    const correlations = Array.isArray(correlationsEnvelope?.correlations)
      ? correlationsEnvelope.correlations
      : [];
    const runsEnvelope = await call("company_os_list_agent_runs", {
      company_id: companyId,
      limit: 1,
    });
    const runs = Array.isArray(runsEnvelope?.runs) ? runsEnvelope.runs : [];
    if (tasks.length !== 0 || correlations.length !== 0 || runs.length !== 0) {
      throw new Error("proof tenant must start with zero tasks, correlations, and runs");
    }
    evidence.fixture_setup.push({
      kind: "clean_scoped_tenant_preflight",
      at: new Date().toISOString(),
      scope_label: scopeLabel,
      tasks: 0,
      correlations: 0,
      runs: 0,
    });
  };
  const sync = () => {
    try {
      const stdout = command(
        process.execPath,
        [resolve(repoRoot, "scripts/sync-br-bv-company-os.mjs")],
        env,
        180_000,
      );
      evidence.fixture_setup.push({
        kind: "projection_sync",
        at: new Date().toISOString(),
        summary: JSON.parse(stdout),
      });
    } catch (error) {
      if (!String(error.message).includes("another Beads projection sync owns")) throw error;
      evidence.fixture_setup.push({
        kind: "projection_sync",
        at: new Date().toISOString(),
        disposition: "waiting_for_supervised_single_writer",
      });
    }
  };
  const createBead = (title, description) => {
    const stdout = command(
      process.execPath,
      [
        resolve(repoRoot, "scripts/br-governed.mjs"),
        "create",
        title,
        "--type",
        "task",
        "--description",
        description,
        "--labels",
        `company-os-auto,mcp-five-loop-proof,${scopeLabel}`,
        "--priority",
        "0",
        "--actor",
        "five-loop-proof",
        "--json",
      ],
      env,
    );
    const issue = parseIssue(stdout);
    evidence.fixture_setup.push({
      kind: "governed_bead_created",
      bead_id: issue.id,
      at: new Date().toISOString(),
    });
    return issue;
  };
  const ensureProofWorkerAuthority = async () => {
    const agentsEnvelope = await apiRequest(
      "GET",
      `/api/company/companies/${companyId}/agents?limit=500&offset=0`,
    );
    let owner = agentsEnvelope?.agents?.find(
      (agent) => agent.name === "owner" && agent.status === "active",
    );
    if (!owner) {
      const created = await apiRequest("POST", `/api/company/companies/${companyId}/agents`, {
        name: "owner",
        role: "owner",
        title: "Five-loop proof owner",
        adapter_config: { source: "isolated-five-loop-proof" },
      });
      owner = created?.agent;
    }
    if (!owner?.id) throw new Error("failed to establish the active owner proof agent");

    let worker = agentsEnvelope?.agents?.find(
      (agent) => agent.name === "codex" && agent.status === "active",
    );
    if (!worker) {
      const created = await apiRequest("POST", `/api/company/companies/${companyId}/agents`, {
        name: "codex",
        role: "worker",
        title: "Five-loop proof worker",
        reports_to: owner.id,
        adapter_type: "codex",
        adapter_config: { source: "isolated-five-loop-proof" },
      });
      worker = created?.agent;
    } else if (worker.reports_to !== owner.id) {
      const updated = await apiRequest(
        "PATCH",
        `/api/company/companies/${companyId}/agents/${worker.id}`,
        { reports_to: owner.id },
      );
      worker = updated?.agent;
    }
    if (!worker?.id) throw new Error("failed to establish the active codex proof worker");
    if (worker.reports_to !== owner.id)
      throw new Error("codex proof worker is not attached to the owner reporting line");

    const issued = await apiRequest(
      "POST",
      `/api/company/companies/${companyId}/work-packages/principal-tokens`,
      { principal: "codex", expires_in_hours: 1, actor: "owner" },
    );
    const workerToken = required(issued?.token, "show-once codex principal token");

    const delegations = await apiRequest(
      "GET",
      `/api/company/companies/${companyId}/work-packages/delegations?limit=500`,
    );
    const requiredScopes = ["company_os:tasks", "company_os:validation"];
    const workerDelegations = [];
    for (const actionScope of requiredScopes) {
      let delegation = delegations?.delegations?.find(
        (candidate) =>
          candidate.grantee === "codex" &&
          candidate.action_scope === actionScope &&
          candidate.status === "active",
      );
      if (!delegation) {
        const granted = await apiRequest(
          "POST",
          `/api/company/companies/${companyId}/work-packages/delegations`,
          {
            grantor: "owner",
            grantee: "codex",
            action_scope: actionScope,
            expires_in_hours: 1,
            actor: "owner",
          },
        );
        delegation = granted?.delegation;
      }
      if (!delegation?.id) throw new Error(`failed to establish codex ${actionScope} delegation`);
      workerDelegations.push(delegation);
    }

    const policy = await apiRequest(
      "POST",
      `/api/company/companies/${companyId}/admission-control/policy/confirm`,
      {
        agent_ref: "codex",
        autonomy_enabled: true,
        kill_switch: false,
        max_concurrent_runs: 2,
        daily_budget_cents: 10_000,
        agent_monthly_budget_cents: 10_000,
        actor: "owner",
      },
    );
    evidence.fixture_setup.push({
      kind: "verified_worker_authority",
      at: new Date().toISOString(),
      owner_agent_id: owner.id,
      worker_agent_id: worker.id,
      worker_reports_to: worker.reports_to,
      principal_token_id: issued.token_id,
      delegation_ids: workerDelegations.map((delegation) => delegation.id),
      policy_receipt_id: policy?.receiptId ?? policy?.receipt_id ?? null,
      // The show-once credential is intentionally never persisted in evidence.
      principal_token_persisted: false,
    });
    return workerToken;
  };
  const prepareAndAwaitClaim = async (bead, task, workerToken) => {
    await waitFor(
      "current Beads eligibility evidence",
      async () => {
        const proof = await projectionProofForBead(bead.id, task.id);
        return proof?.evidence_state === "current" ? proof : null;
      },
      { timeoutMs: 240_000, intervalMs: 1_000 },
    );
    const prepared = await apiRequest(
      "POST",
      `/api/company/companies/${companyId}/flywheel/claim-offers`,
      {
        task_id: task.id,
        bead_id: bead.id,
        idempotency_key: `five-loop-claim-${suffix}-${bead.id}`,
      },
      undefined,
      workerToken,
    );
    const operationId = required(prepared?.operation?.id, "prepared governed claim operation id");
    const applied = await waitFor(
      "applied governed Beads claim",
      async () => {
        const detail = await call("company_os_get_beads_outbox_operation", {
          company_id: companyId,
          operation_id: operationId,
        });
        return detail?.operation?.status === "applied" ? detail.operation : null;
      },
      { timeoutMs: 180_000, intervalMs: 1_000 },
    );
    evidence.fixture_setup.push({
      kind: "governed_worker_claim_handoff",
      at: new Date().toISOString(),
      bead_id: bead.id,
      task_id: task.id,
      operation_id: operationId,
      status: applied.status,
    });

    return applied;
  };

  // Model authority is a property of the LANE, not of how far a run gets, so it
  // is captured during preflight rather than at claim handoff. Capturing it late
  // made every early failure also report model_authority_missing, which buries
  // the real cause under a second, misleading failure code.
  const recordModelAuthority = async () => {
    try {
      const active = await apiRequest("GET", `api/company/companies/${companyId}/models/active`);
      evidence.model_authority = modelAuthorityFromActiveResponse(active);
    } catch (error) {
      // An unreadable record must not pass as "adopted, not forced". `forced:
      // false` here is not a claim that it wasn't forced — it is unknown. What
      // prevents a clean read is model_id staying null, which the validator
      // rejects as model_authority_model_id_missing.
      evidence.model_authority = {
        model_id: null,
        forced: false,
        unreadable: safeFailureMessage(error),
      };
    }
  };

  let failure = null;
  try {
    const initialHealth = await call("company_os_health");
    if (initialHealth?.postgres_ok !== true)
      throw new Error("Company OS PostgreSQL is not healthy");
    const companyEnvelope = await call("company_os_get_company", { company_id: companyId });
    const authenticatedCompany = companyEnvelope?.company ?? companyEnvelope;
    if (authenticatedCompany?.id !== companyId) {
      throw new Error("authenticated MCP company preflight returned the wrong tenant");
    }
    await recordModelAuthority();
    const initialExecutor =
      initialHealth?.worker_supervision?.workers?.["beads-outbox-executor"]?.health;
    await delay(
      Math.max(2_500, Number(process.env.HSM_BEADS_OUTBOX_WORKER_INTERVAL_MS || 2_000) + 250),
    );
    const stableHealth = await call("company_os_health");
    const stableExecutor =
      stableHealth?.worker_supervision?.workers?.["beads-outbox-executor"]?.health;
    // Two independent conditions used to share one message that named only the
    // Beads executor. A stale unrelated worker flips the aggregate `healthy`
    // flag, and the proof would then report "duplicate or unstable Beads
    // executors" while the executor was perfectly stable — sending whoever runs
    // this to debug the wrong subsystem. Report which one actually failed.
    const executorUnstable =
      !initialExecutor?.external_instance_id ||
      initialExecutor.external_instance_id !== stableExecutor?.external_instance_id ||
      initialExecutor.restart_count !== stableExecutor?.restart_count;
    if (executorUnstable) {
      throw new Error(
        "Company OS supervisor preflight detected duplicate or unstable Beads executors: " +
          `instance ${initialExecutor?.external_instance_id ?? "absent"} -> ${stableExecutor?.external_instance_id ?? "absent"}, ` +
          `restart_count ${initialExecutor?.restart_count ?? "absent"} -> ${stableExecutor?.restart_count ?? "absent"}`,
      );
    }
    const unhealthy = [initialHealth, stableHealth].find(
      (sample) => sample?.worker_supervision?.healthy !== true,
    );
    if (unhealthy) {
      const supervision = unhealthy.worker_supervision ?? {};
      const failing = Array.isArray(supervision.failing_workers) ? supervision.failing_workers : [];
      const reasons = Array.isArray(supervision.reasons)
        ? supervision.reasons.map(
            (reason) => `${reason?.worker_id ?? "unknown"}:${reason?.code ?? "unknown"}`,
          )
        : [];
      throw new Error(
        "Company OS worker supervision is not healthy, so the proof cannot attribute later failures: " +
          `status=${supervision.status ?? "unknown"}, failing=[${failing.join(", ")}], reasons=[${reasons.join(", ")}]`,
      );
    }
    evidence.fixture_setup.push({
      kind: "authenticated_runtime_preflight",
      at: new Date().toISOString(),
      company_id: authenticatedCompany.id,
      executor_instance_id: stableExecutor.external_instance_id,
      executor_restart_count: stableExecutor.restart_count,
    });
    const initialOutboxPid = required(
      readPid(outboxPidFile),
      `live Beads outbox pid file ${outboxPidFile}`,
    );
    const outboxCommand = command("ps", ["-p", String(initialOutboxPid), "-o", "command="], env);
    if (
      !outboxCommand.includes("company-os-beads-outbox-worker.mjs") ||
      !outboxCommand.includes("--watch")
    ) {
      throw new Error(
        `refused to kill pid ${initialOutboxPid}: command is not the supervised Beads outbox worker`,
      );
    }
    process.kill(initialOutboxPid, "SIGKILL");
    const restartedOutbox = await waitFor(
      "shell-supervised Beads outbox restart",
      async () => {
        const pid = readPid(outboxPidFile);
        if (!pid || pid === initialOutboxPid || !pidAlive(pid)) return null;
        const health = await call("company_os_health");
        const executor = health?.worker_supervision?.workers?.["beads-outbox-executor"]?.health;
        return health?.worker_supervision?.healthy === true &&
          executor?.external_instance_id &&
          executor.external_instance_id !== stableExecutor.external_instance_id &&
          executor.restart_count > stableExecutor.restart_count
          ? { pid, executor }
          : null;
      },
      { timeoutMs: 120_000, intervalMs: 500 },
    );
    evidence.sidecar_restart = {
      sidecar: "beads-outbox-executor",
      pid_file: outboxPidFile,
      pid_before: initialOutboxPid,
      pid_after: restartedOutbox.pid,
      old_pid_dead: !pidAlive(initialOutboxPid),
      new_pid_alive: pidAlive(restartedOutbox.pid),
      external_instance_id_before: stableExecutor.external_instance_id,
      external_instance_id_after: restartedOutbox.executor.external_instance_id,
      restart_count_before: stableExecutor.restart_count,
      restart_count_after: restartedOutbox.executor.restart_count,
      projection_pid_observed: required(
        readPid(projectionPidFile),
        `live Beads projection pid file ${projectionPidFile}`,
      ),
    };
    await ensureCleanProofTenant();
    const workerToken = await ensureProofWorkerAuthority();

    const crashBead = createBead(
      `MCP five-loop crash-resume proof ${suffix}`,
      "Isolated Company OS autonomy proof. Mandatory first action: run the shell command `sleep 90`. After it returns, report that the bounded proof wait completed successfully. Do not edit repository files.",
    );
    sync();
    const crashTask = await waitFor("projected crash-proof task", () => taskForBead(crashBead.id), {
      timeoutMs: 240_000,
    });
    const crashClaim = await prepareAndAwaitClaim(crashBead, crashTask, workerToken);
    const initialRun = await waitFor(
      "automatic native claim",
      async () => {
        const runs = await runsForTask(crashTask.id);
        return runs.find(
          (candidate) =>
            candidate.status === "running" &&
            candidate.external_system === "hsm" &&
            candidate.lease?.worker_lease_generation,
        );
      },
      { timeoutMs: 180_000, intervalMs: 500 },
    );
    const initialRunDetail = (
      await call("company_os_get_agent_run", { company_id: companyId, run_id: initialRun.id })
    ).run;
    const initialPid = required(readPid(pidFile), `live console pid file ${pidFile}`);
    const ps = command("ps", ["-p", String(initialPid), "-o", "command="], env);
    if (!ps.includes("hsm_console"))
      throw new Error(`refused to kill pid ${initialPid}: command is not hsm_console`);
    process.kill(initialPid, "SIGKILL");
    const restartedPid = await waitFor(
      "shell-supervised hsm_console restart",
      async () => {
        const pid = readPid(pidFile);
        if (!pid || pid === initialPid || !pidAlive(pid)) return null;
        try {
          await call("company_os_health");
          return pid;
        } catch {
          return null;
        }
      },
      { timeoutMs: 120_000, intervalMs: 500 },
    );
    const recoveredRun = await waitFor(
      "expired native lease reclaim",
      async () => {
        const detail = await call("company_os_get_agent_run", {
          company_id: companyId,
          run_id: initialRun.id,
        });
        const run = detail.run;
        const receipt = await recoveryReceiptForRun(crashTask.id, initialRun.id);
        return receipt &&
          run?.lease?.worker_lease_generation !== initialRunDetail.lease.worker_lease_generation
          ? { run, receipt }
          : null;
      },
      { timeoutMs, intervalMs: 2_000 },
    );
    evidence.crash_and_resume = {
      task_id: crashTask.id,
      run_id: initialRun.id,
      claim_operation_id: crashClaim.id,
      native_session_id_before: initialRunDetail.lease.native_session_id,
      native_session_id_after: recoveredRun.run.lease.native_session_id,
      lease_generation_before: initialRunDetail.lease.worker_lease_generation,
      lease_generation_after: recoveredRun.run.lease.worker_lease_generation,
      recovery_count: recoveredRun.receipt.count,
      recovery_receipt: recoveredRun.receipt.latest,
      console_pid_before: initialPid,
      console_pid_after: restartedPid,
      same_run: recoveredRun.run.id === initialRun.id,
      same_session:
        recoveredRun.run.lease.native_session_id === initialRunDetail.lease.native_session_id,
    };
    if (!evidence.crash_and_resume.same_run || !evidence.crash_and_resume.same_session) {
      throw new Error("crash recovery changed the run or native session identity");
    }

    const completedTask = await waitFor(
      "automatic task completion",
      async () => {
        const task = await taskForBead(crashBead.id);
        return ["done", "closed"].includes(task?.state) ? task : null;
      },
      { timeoutMs, intervalMs: 2_000 },
    );
    const appliedOutbox = await waitFor(
      "automatic governed Beads close settlement",
      async () => {
        const page = await call("company_os_list_beads_outbox", {
          company_id: companyId,
          status: "applied",
          limit: 100,
        });
        return (
          page.operations?.find(
            (operation) => operation.bead_id === crashBead.id && operation.operation === "close",
          ) ?? null
        );
      },
      { timeoutMs, intervalMs: 2_000 },
    );
    const outboxDetail = await call("company_os_get_beads_outbox_operation", {
      company_id: companyId,
      operation_id: appliedOutbox.id,
    });
    const completionEvents = await call("company_os_list_task_events", {
      company_id: companyId,
      task_id: crashTask.id,
      limit: 2_000,
    });
    evidence.automatic_claim_and_completion = {
      bead_id: crashBead.id,
      task_id: completedTask.id,
      final_state: completedTask.state,
      run_id: initialRun.id,
      outbox_operation: outboxDetail,
      task_events: completionEvents,
    };

    const failureBead = createBead(
      `MCP five-loop approved-recovery proof ${suffix}`,
      "Isolated failure/recovery proof. Run the shell command `false` as the required task action. A non-zero result means this task failed: do not mask it as success and do not edit repository files.",
    );
    sync();
    const failureTask = await waitFor(
      "projected failure-proof task",
      () => taskForBead(failureBead.id),
      { timeoutMs: 240_000 },
    );
    await prepareAndAwaitClaim(failureBead, failureTask, workerToken);
    await waitFor(
      "native failure run",
      async () => {
        const runs = await runsForTask(failureTask.id);
        return runs.find((candidate) => candidate.status === "error") ?? null;
      },
      { timeoutMs, intervalMs: 2_000 },
    );
    const proposal = await waitFor(
      "automatic replanner proposal",
      async () => {
        const tasks = await listTasks();
        return tasks.find(
          (task) =>
            task.parent_task_id === failureTask.id &&
            task.capability_refs?.some(
              (ref) => ref.kind === "replanner" && ref.ref === "replan_proposal",
            ),
        );
      },
      { timeoutMs, intervalMs: 5_000 },
    );
    await apiRequest(
      "POST",
      `/api/company/tasks/${proposal.id}/decision`,
      {
        decision_mode: "auto",
        actor: "five-loop-proof",
        reason: "retry",
      },
      `five-loop-recovery-${suffix}`,
    );
    const recovery = await waitFor(
      "automatic approved recovery execution",
      async () => {
        const page = await call("company_os_list_recovery_executions", {
          company_id: companyId,
          proposal_task_id: proposal.id,
          status: "applied",
          limit: 20,
        });
        return page.executions?.[0] ?? page.recovery_executions?.[0] ?? null;
      },
      { timeoutMs: 300_000, intervalMs: 2_000 },
    );
    const recoveryEvents = await call("company_os_list_task_events", {
      company_id: companyId,
      task_id: proposal.id,
      limit: 2_000,
    });
    evidence.approved_recovery = {
      failed_task_id: failureTask.id,
      proposal_task_id: proposal.id,
      execution: recovery,
      proposal_events: recoveryEvents,
    };

    sync();
    const projectionPages = await waitFor(
      "complete zero-drift projection scan",
      async () => {
        const pages = [];
        let cursor;
        do {
          const page = await call("company_os_list_beads_projection_proofs", {
            company_id: companyId,
            limit: 100,
            ...(cursor ? { cursor } : {}),
          });
          pages.push(page);
          cursor = page.next_cursor || undefined;
        } while (cursor);
        const proofBeadsPresent = [crashBead.id, failureBead.id].every((id) =>
          pages.some((page) => page.proofs?.some((proof) => proof.bead_id === id)),
        );
        const proofIds = new Set([crashBead.id, failureBead.id]);
        const scopedOnly = pages.every(
          (page) =>
            page.total_links === proofIds.size &&
            page.proofs?.every((proof) => proofIds.has(proof.bead_id)),
        );
        return proofBeadsPresent && scopedOnly && pages.every((page) => page.zero_drift === true)
          ? pages
          : null;
      },
      { timeoutMs: 300_000, intervalMs: 5_000 },
    );
    const finalProjection = projectionPages.at(-1);
    if (
      !projectionPages.every(
        (page) => page.zero_drift === true && page.complete === (page.next_cursor == null),
      )
    ) {
      throw new Error(
        "MCP projection scan did not prove stable zero drift on every snapshot-bound page",
      );
    }
    evidence.beads_synchronization = {
      snapshot_as_of: projectionPages[0].snapshot_as_of,
      total_links: projectionPages[0].total_links,
      pages: projectionPages.length,
      integrity: projectionPages[0].integrity,
      zero_drift: finalProjection.zero_drift,
      proof_beads_present: [crashBead.id, failureBead.id].every((id) =>
        projectionPages.some((page) => page.proofs?.some((proof) => proof.bead_id === id)),
      ),
      scope_label: scopeLabel,
      scoped_only: projectionPages.every((page) => page.total_links === 2),
    };
    if (!evidence.beads_synchronization.proof_beads_present)
      throw new Error("proof Beads were missing from the complete MCP scan");

    const soakStarted = Date.now();
    const samples = [];
    while (Date.now() - soakStarted < soakMs) {
      const health = await call("company_os_health");
      if (health?.worker_supervision?.healthy !== true)
        throw new Error("worker supervision degraded during unattended soak");
      const pid = readPid(pidFile);
      if (!pid || !pidAlive(pid))
        throw new Error("hsm_console was not live during unattended soak");
      samples.push({
        at: new Date().toISOString(),
        pid,
        worker_supervision: health.worker_supervision,
      });
      await delay(Math.min(5_000, Math.max(250, soakMs - (Date.now() - soakStarted))));
    }
    evidence.unattended_soak = { duration_ms: Date.now() - soakStarted, samples };
    evidence.completed_at = new Date().toISOString();
    evidence.passed = true;
  } catch (error) {
    failure = {
      name: error instanceof Error ? error.name : "Error",
      message: safeFailureMessage(error),
    };
    throw error;
  } finally {
    if (failure) evidence.failure = failure;
    if (failure) {
      // A failed run must not strand its P0 fixture beads in_progress (five
      // accumulated before this cleanup existed). Best-effort, outcome recorded
      // in the artifact.
      for (const entry of evidence.fixture_setup) {
        if (entry.kind !== "governed_bead_created") continue;
        try {
          command(
            process.execPath,
            [
              resolve(repoRoot, "scripts/br-governed.mjs"),
              "close",
              entry.bead_id,
              "--reason",
              `five-loop proof ${suffix} failed (${failure.message}); closing its fixture bead so it cannot strand in_progress`,
              "--actor",
              "five-loop-proof",
            ],
            env,
          );
          entry.cleanup = "closed_after_failure";
        } catch (cleanupError) {
          entry.cleanup = `close_failed: ${safeFailureMessage(cleanupError)}`;
        }
      }
    }
    const acceptance = validateFiveLoopArtifact(evidence);
    evidence.acceptance = acceptance;
    if (evidence.passed === true && !acceptance.ok) evidence.passed = false;
    await client.close();
    const artifactDir = resolve(repoRoot, "artifacts/company-os-five-loop");
    mkdirSync(artifactDir, { recursive: true, mode: 0o700 });
    const artifact = resolve(artifactDir, `${suffix}.json`);
    writeFileSync(artifact, `${JSON.stringify(evidence, null, 2)}\n`, { mode: 0o600 });
    process.stdout.write(
      `${JSON.stringify({ artifact, passed: evidence.passed === true, proof_id: suffix })}\n`,
    );
  }
}

if (process.argv.includes("--help") || process.argv.includes("-h")) {
  process.stdout.write(`${usage()}\n`);
} else if (process.argv.includes("--preflight")) {
  const report = preflightReport();
  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
  process.exitCode = report.ready ? 0 : 1;
} else {
  run().catch((error) => {
    process.stderr.write(
      `company-os-five-loop-proof: ${error instanceof Error ? error.stack || error.message : String(error)}\n`,
    );
    process.exitCode = 1;
  });
}
