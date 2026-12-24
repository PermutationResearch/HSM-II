#!/usr/bin/env node

import { createHash, randomUUID } from "node:crypto";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { issueFromShow, revisionFingerprint } from "./lib/bead-fingerprint.mjs";
import { createWorkerIdentity, EnrollmentRequired } from "./lib/beads-outbox-worker-identity.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const BEAD_ID_RE = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;
const TERMINAL_STATUSES = new Set(["closed", "tombstone"]);

function first(values) {
  return values.find((value) => typeof value === "string" && value.trim())?.trim() ?? "";
}

function parseBinding(path) {
  if (!path || !existsSync(path)) return {};
  const values = {};
  for (const line of readFileSync(path, "utf8").split(/\r?\n/)) {
    const match = /^([A-Z][A-Z0-9_]*)=(.*)$/.exec(line.trim());
    if (match) values[match[1]] = match[2].trim();
  }
  return values;
}

export function resolveWorkerConfig(env = process.env, repoRoot = REPO_ROOT) {
  const bindingPath = first([env.HSM_BR_BV_BINDING_FILE, resolve(repoRoot, ".env.br-bv.local")]);
  const binding = parseBinding(bindingPath);
  const bearerPath = first([
    env.HSM_COMPANY_API_BEARER_FILE,
    resolve(
      env.HSM_COMPANY_OS_AUTH_HOME || env.HSMII_HOME || resolve(homedir(), ".hsmii"),
      "company-os-api.bearer",
    ),
  ]);
  const companyId = first([
    env.HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID,
    env.HSM_COMPANY_ID,
    binding.HSM_COMPANY_ID,
  ]);
  // Break-glass only. The worker normally enrolls its own identity
  // (scripts/lib/beads-outbox-worker-identity.mjs); it no longer borrows the
  // binding file's HSM_PRINCIPAL_TOKEN.
  const principalToken = first([env.HSM_BEADS_OUTBOX_EXECUTOR_PRINCIPAL_TOKEN]);
  const authHome = env.HSM_COMPANY_OS_AUTH_HOME || env.HSMII_HOME || resolve(homedir(), ".hsmii");
  const executorToken = first([
    env.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN,
    binding.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN,
  ]);
  const bearerToken = first([
    env.HSM_COMPANY_API_BEARER_TOKEN,
    env.HSM_COMPANY_API_TOKEN,
    existsSync(bearerPath) ? readFileSync(bearerPath, "utf8") : "",
  ]);
  const intervalMs = Number.parseInt(env.HSM_BEADS_OUTBOX_WORKER_INTERVAL_MS || "2000", 10);
  const limit = Number.parseInt(env.HSM_BEADS_OUTBOX_WORKER_BATCH_SIZE || "25", 10);
  const reconcileGraceMs = Number.parseInt(env.HSM_BEADS_OUTBOX_RECONCILE_GRACE_MS || "10000", 10);
  if (!UUID_RE.test(companyId))
    throw new Error("a valid company-bound Beads executor company id is required");
  if (!executorToken) throw new Error("HSM_BEADS_OUTBOX_EXECUTOR_TOKEN is required");
  if (!Number.isInteger(intervalMs) || intervalMs < 250 || intervalMs > 300_000) {
    throw new Error("HSM_BEADS_OUTBOX_WORKER_INTERVAL_MS must be between 250 and 300000");
  }
  if (!Number.isInteger(limit) || limit < 1 || limit > 100) {
    throw new Error("HSM_BEADS_OUTBOX_WORKER_BATCH_SIZE must be between 1 and 100");
  }
  if (
    !Number.isInteger(reconcileGraceMs) ||
    reconcileGraceMs < 1_000 ||
    reconcileGraceMs > 300_000
  ) {
    throw new Error("HSM_BEADS_OUTBOX_RECONCILE_GRACE_MS must be between 1000 and 300000");
  }
  return {
    repoRoot,
    apiBase: first([
      env.HSM_CONSOLE_URL,
      env.HSM_COMPANY_API_BASE,
      "http://127.0.0.1:3847",
    ]).replace(/\/+$/, ""),
    companyId,
    principalToken,
    executorToken,
    bearerToken,
    actor: first([env.HSM_BEADS_OUTBOX_EXECUTOR_ACTOR, "company-os-beads-executor"]),
    version: first([env.HSM_BEADS_OUTBOX_EXECUTOR_VERSION, "v1"]),
    instanceId: first([env.HSM_BEADS_OUTBOX_WORKER_INSTANCE_ID, randomUUID()]),
    storePath: first([
      env.HSM_BEADS_OUTBOX_WORKER_IDENTITY_FILE,
      resolve(authHome, "beads-outbox-worker", `${companyId}.json`),
    ]),
    consoleUrl: first([
      env.HSM_COMPANY_CONSOLE_URL,
      `http://127.0.0.1:${env.HSM_COMPANY_CONSOLE_PORT || "3050"}`,
    ]).replace(/\/+$/, ""),
    hostLabel: first([env.HSM_BEADS_OUTBOX_WORKER_HOST_LABEL]),
    intervalMs,
    limit,
    reconcileGraceMs,
  };
}

function digest(value) {
  return createHash("sha256").update(JSON.stringify(value)).digest("hex");
}

const normalizeIssue = issueFromShow;

function parseCommandJson(result) {
  if (result.status !== 0) return null;
  try {
    return JSON.parse(result.stdout || "null");
  } catch {
    return null;
  }
}

export function runGoverned(config, args, spawn = spawnSync) {
  const result = spawn(
    process.execPath,
    [resolve(config.repoRoot, "scripts/br-governed.mjs"), ...args],
    {
      cwd: config.repoRoot,
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      env: process.env,
    },
  );
  return {
    status: Number.isInteger(result.status) ? result.status : null,
    stdout: result.stdout || "",
    stderr: result.stderr || "",
    error: result.error ? String(result.error.message || result.error) : null,
  };
}

function expectedApplied(operation, status) {
  return operation.operation === "claim" ? status === "in_progress" : TERMINAL_STATUSES.has(status);
}

function canonicalRead(config, operation, command) {
  const firstRead = command(config, ["show", operation.bead_id, "--json"]);
  const secondRead = command(config, ["show", operation.bead_id, "--json"]);
  const firstIssue = normalizeIssue(parseCommandJson(firstRead));
  const secondIssue = normalizeIssue(parseCommandJson(secondRead));
  const firstStatus = typeof firstIssue?.status === "string" ? firstIssue.status : null;
  const secondStatus = typeof secondIssue?.status === "string" ? secondIssue.status : null;
  const firstRevision =
    firstIssue?.id === operation.bead_id ? revisionFingerprint(firstIssue) : null;
  const secondRevision =
    secondIssue?.id === operation.bead_id ? revisionFingerprint(secondIssue) : null;
  return {
    stable:
      firstRead.status === 0 &&
      secondRead.status === 0 &&
      firstStatus != null &&
      firstStatus === secondStatus,
    status: firstStatus === secondStatus ? firstStatus : null,
    revision: firstRevision === secondRevision ? firstRevision : null,
    assignee: firstIssue?.assignee === secondIssue?.assignee ? firstIssue?.assignee : null,
    resultDigest: digest({
      schema: "company_os.bead_outbox_readback.v1",
      bead_id: operation.bead_id,
      first_status: firstStatus,
      second_status: secondStatus,
      first_exit: firstRead.status,
      second_exit: secondRead.status,
    }),
  };
}

async function send(
  config,
  path,
  { method = "GET", body, fetchImpl = fetch, principalToken = null } = {},
) {
  const company = `/api/company/companies/${encodeURIComponent(config.companyId)}`;
  if (path !== company && !path.startsWith(`${company}/`))
    throw new Error("refused cross-company Beads executor request");
  const headers = {
    accept: "application/json",
    "x-hsm-beads-outbox-executor": config.executorToken,
    // Binds the token to this company, so it cannot be replayed against another.
    "x-hsm-principal-company-id": config.companyId,
  };
  if (principalToken) headers["x-hsm-principal-token"] = principalToken;
  if (config.bearerToken) headers.authorization = `Bearer ${config.bearerToken}`;
  if (body !== undefined) headers["content-type"] = "application/json";
  const response = await fetchImpl(`${config.apiBase}${path}`, {
    method,
    headers,
    redirect: "error",
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(15_000),
  });
  const text = await response.text();
  let value = null;
  try {
    value = text ? JSON.parse(text) : null;
  } catch {
    value = { error: text };
  }
  return { status: response.status, ok: response.ok, body: value, text };
}

export async function apiRequest(
  config,
  path,
  { method = "GET", body, fetchImpl = fetch, principalToken = config.principalToken } = {},
) {
  const response = await send(config, path, { method, body, fetchImpl, principalToken });
  if (!response.ok) {
    const error = new Error(
      `${method} ${path} returned HTTP ${response.status}: ${response.body?.error ?? response.text}`,
    );
    error.status = response.status;
    throw error;
  }
  return response.body;
}

/** Executor-lane POST for the identity's own enrollment calls: no principal token, status returned not thrown. */
export function executorCall(config, path, body, fetchImpl = fetch) {
  return send(config, path, { method: "POST", body, fetchImpl });
}

// Every queue call carries the worker's current access token.
function authorizedRequest(identity, fetchImpl) {
  return (config, path, options = {}) =>
    identity.withAccess((principalToken) =>
      apiRequest(config, path, { fetchImpl, ...options, principalToken }),
    );
}

function operationPath(config, operation, suffix) {
  if (
    operation.company_id !== config.companyId ||
    !UUID_RE.test(operation.id) ||
    !BEAD_ID_RE.test(operation.bead_id)
  ) {
    throw new Error("refused malformed or cross-company Beads outbox operation");
  }
  return `/api/company/companies/${encodeURIComponent(config.companyId)}/beads/outbox/${encodeURIComponent(operation.id)}/${suffix}`;
}

function operationDetailPath(config, operation) {
  if (
    operation.company_id !== config.companyId ||
    !UUID_RE.test(operation.id) ||
    !BEAD_ID_RE.test(operation.bead_id)
  ) {
    throw new Error("refused malformed or cross-company Beads outbox operation");
  }
  return `/api/company/companies/${encodeURIComponent(config.companyId)}/beads/outbox/${encodeURIComponent(operation.id)}`;
}

async function observe(config, operation, observation, request, suffix = "observe") {
  return request(config, operationPath(config, operation, suffix), {
    method: "POST",
    body: observation,
  });
}

async function settleFromReadback(config, operation, request, command, suffix) {
  const readback = canonicalRead(config, operation, command);
  if (!readback.stable) {
    if (suffix === "observe") {
      await observe(
        config,
        operation,
        {
          classification: "ambiguous",
          external_status: "unknown",
          exit_code: null,
          result_digest: readback.resultDigest,
        },
        request,
        suffix,
      );
    }
    return { operation_id: operation.id, outcome: "reconciliation_required" };
  }
  const applied =
    expectedApplied(operation, readback.status) &&
    (operation.operation !== "claim" ||
      (readback.revision != null && readback.assignee === config.actor));
  if (!applied && suffix === "observe") {
    await observe(
      config,
      operation,
      {
        classification: "ambiguous",
        external_status: readback.status,
        exit_code: null,
        result_digest: readback.resultDigest,
      },
      request,
      suffix,
    );
    return { operation_id: operation.id, outcome: "reconciliation_required" };
  }
  if (!applied && suffix === "reconcile") {
    const detail = await request(config, operationDetailPath(config, operation));
    const attempts = Array.isArray(detail?.attempts) ? detail.attempts : [];
    const startedAt = attempts.at(-1)?.started_at;
    const ageMs = typeof startedAt === "string" ? Date.now() - Date.parse(startedAt) : Number.NaN;
    if (!Number.isFinite(ageMs) || ageMs < config.reconcileGraceMs) {
      return { operation_id: operation.id, outcome: "reconciliation_waiting_for_grace" };
    }
  }
  await observe(
    config,
    operation,
    {
      classification: applied ? "lost_success" : "refused",
      external_status: readback.status,
      exit_code: null,
      result_digest: readback.resultDigest,
    },
    request,
    suffix,
  );
  return {
    operation_id: operation.id,
    outcome: applied ? "applied_from_readback" : "refused_from_readback",
  };
}

function failingGates(payload) {
  const rows = Array.isArray(payload?.results)
    ? payload.results
    : Array.isArray(payload)
      ? payload
      : [];
  return rows.filter(
    (row) =>
      row &&
      typeof row === "object" &&
      !["pass", "passed", "success"].includes(
        String(row.status || row.verdict || "").toLowerCase(),
      ),
  );
}

function closeReason(operation) {
  return `Company OS terminal settlement ${operation.id}`;
}

// Reads the Bead the operation will mutate. `missing` is only br's explicit
// not-found answer; any other failure is `unreadable` and leaves the operation
// prepared for the next drain.
function readBefore(config, operation, command) {
  const shown = command(config, ["show", operation.bead_id, "--json"]);
  let payload = null;
  try {
    payload = JSON.parse(shown.stdout || "null");
  } catch {
    return { state: "unreadable" };
  }
  const issue = normalizeIssue(payload);
  if (shown.status === 0 && issue?.id === operation.bead_id) {
    return { state: "present", issue, revision: revisionFingerprint(issue) };
  }
  return issue?.error?.code === "ISSUE_NOT_FOUND" ? { state: "missing" } : { state: "unreadable" };
}

// The exact revision this operation's own write produces, derived from br's
// observed field changes: a claim sets status and assignee, a close sets
// status and close_reason. Anything else differing afterwards was not ours.
function expectedAfter(config, operation, issue) {
  const next =
    operation.operation === "claim"
      ? { ...issue, status: "in_progress", assignee: config.actor }
      : { ...issue, status: "closed", close_reason: closeReason(operation) };
  return revisionFingerprint(next);
}

function revisionConflict(result) {
  if (result.status !== 5) return null;
  for (const line of (result.stderr || "").split("\n")) {
    try {
      const parsed = JSON.parse(line);
      if (parsed?.schema === "hsm.br_governed.revision_conflict.v1") return parsed;
    } catch {}
  }
  return null;
}

async function executePrepared(config, operation, request, command) {
  const before = readBefore(config, operation, command);
  if (before.state === "unreadable")
    return { operation_id: operation.id, outcome: "before_read_unavailable" };
  const executionKey = digest({
    schema: "company_os.bead_outbox.execution_key.v1",
    operation_id: operation.id,
    request_hash: operation.request_hash,
  });
  const begun = await request(config, operationPath(config, operation, "begin"), {
    method: "POST",
    body: { execution_key: executionKey, executor_version: config.version },
  });
  if (begun?.created !== true) {
    if (begun?.operation_status === "applied" || begun?.operation_status === "refused") {
      return { operation_id: operation.id, outcome: `already_${begun.operation_status}` };
    }
    return settleFromReadback(config, operation, request, command, "observe");
  }

  if (before.state === "missing") {
    await observe(
      config,
      operation,
      {
        classification: "refused",
        external_status: "missing",
        exit_code: null,
        result_digest: digest({
          schema: "company_os.bead_outbox_missing.v1",
          bead_id: operation.bead_id,
        }),
      },
      request,
    );
    return { operation_id: operation.id, outcome: "refused_missing" };
  }

  let gateDigest = null;
  if (operation.operation === "close") {
    const gates = command(config, [
      "gate",
      "list",
      operation.bead_id,
      "--robot",
      "--actor",
      config.actor,
    ]);
    const gatePayload = parseCommandJson(gates);
    gateDigest = digest({ exit: gates.status, payload: gatePayload });
    const failing =
      gates.status === 0 ? failingGates(gatePayload) : [{ name: "gate-ledger-unreadable" }];
    if (failing.length > 0) {
      await observe(
        config,
        operation,
        {
          classification: "gate_failed",
          external_status: "unknown",
          exit_code: gates.status,
          result_digest: digest({ kind: "gate_failure", failing }),
          gate_evidence_digest: gateDigest,
        },
        request,
      );
      return { operation_id: operation.id, outcome: "gate_failed" };
    }
  }

  const revisions = {
    expected_before: before.revision,
    expected_after: expectedAfter(config, operation, before.issue),
  };
  const guard = ["--if-revision", before.revision];
  const args =
    operation.operation === "claim"
      ? ["update", operation.bead_id, "--claim", "--actor", config.actor, "--json", ...guard]
      : [
          "close",
          operation.bead_id,
          "--actor",
          config.actor,
          "--json",
          "--reason",
          closeReason(operation),
          ...guard,
        ];
  const result = command(config, args);
  const conflict = revisionConflict(result);
  const readback = canonicalRead(config, operation, command);
  revisions.observed = readback.revision;
  const reachedStatus = readback.stable && expectedApplied(operation, readback.status);
  // A conflict means the guarded write was refused before br ran: the Bead
  // changed after this worker read it, so the prepared intent is stale.
  const classification = conflict
    ? "stale_claim"
    : reachedStatus && readback.revision === revisions.expected_after
      ? "applied"
      : reachedStatus || result.status == null || !readback.stable
        ? "ambiguous"
        : "command_failed";
  await observe(
    config,
    operation,
    {
      classification,
      external_status: readback.stable ? readback.status : "unknown",
      exit_code: result.status,
      result_digest: digest({
        schema: "company_os.bead_outbox_command_result.v2",
        exit: result.status,
        stdout_sha256: digest(result.stdout),
        stderr_sha256: digest(result.stderr),
        readback_digest: readback.resultDigest,
        ...revisions,
      }),
      ...(gateDigest ? { gate_evidence_digest: gateDigest } : {}),
    },
    request,
  );
  return {
    operation_id: operation.id,
    outcome: conflict ? "revision_conflict" : classification,
    revisions,
  };
}

// Execute one already-authorized operation through the same guarded write and
// durable observation boundary as the queue worker. Callers cannot prepare one.
export async function executeObservedBoundary(
  config,
  operation,
  { request = apiRequest, command = runGoverned } = {},
) {
  operationPath(config, operation, "begin");
  if (!["claim", "close"].includes(operation.operation))
    throw new Error("unsupported outbox operation");
  if (operation.status === "prepared") return executePrepared(config, operation, request, command);
  if (["executing", "reconciliation_required"].includes(operation.status))
    return settleFromReadback(
      config,
      operation,
      request,
      command,
      operation.status === "executing" ? "observe" : "reconcile",
    );
  if (["applied", "refused"].includes(operation.status))
    return { operation_id: operation.id, outcome: `already_${operation.status}` };
  throw new Error("unsupported outbox operation status");
}

async function listOperations(config, status, request) {
  const path = `/api/company/companies/${encodeURIComponent(config.companyId)}/beads/outbox?status=${encodeURIComponent(status)}&limit=${config.limit}`;
  const body = await request(config, path);
  return Array.isArray(body?.operations) ? body.operations : [];
}

export async function drainOnce(config, dependencies = {}) {
  const identity =
    dependencies.identity ??
    createWorkerIdentity({
      config,
      call: (cfg, path, body) => executorCall(cfg, path, body, dependencies.fetchImpl),
      log: dependencies.log,
    });
  const standing = await identity.ensure();
  if (standing.state !== "enrolled") {
    return [{ operation_id: null, outcome: standing.state, user_code: standing.user_code }];
  }
  const request = dependencies.request ?? authorizedRequest(identity, dependencies.fetchImpl);
  const command = dependencies.command ?? runGoverned;
  try {
    return await drainQueue(config, request, command);
  } catch (error) {
    if (error instanceof EnrollmentRequired)
      return [{ operation_id: null, outcome: "enrollment_required" }];
    throw error;
  }
}

async function drainQueue(config, request, command) {
  const results = [];
  await request(
    config,
    `/api/company/companies/${encodeURIComponent(config.companyId)}/beads/outbox/heartbeat`,
    { method: "POST", body: { instance_id: config.instanceId } },
  );
  for (const status of ["executing", "reconciliation_required", "prepared"]) {
    const operations = await listOperations(config, status, request);
    for (const operation of operations) {
      try {
        if (status === "prepared")
          results.push(await executePrepared(config, operation, request, command));
        else
          results.push(
            await settleFromReadback(
              config,
              operation,
              request,
              command,
              status === "executing" ? "observe" : "reconcile",
            ),
          );
      } catch (error) {
        results.push({
          operation_id: operation?.id ?? null,
          outcome: "worker_error",
          error: error instanceof Error ? error.message : String(error),
        });
      }
    }
  }
  return results;
}

// The server asks enrollment pollers to wait at least this long between polls.
const ENROLLMENT_POLL_MS = 5_000;

export async function watch(config, dependencies = {}) {
  const delay =
    dependencies.delay ?? ((ms) => new Promise((resolveDelay) => setTimeout(resolveDelay, ms)));
  let lastStanding = null;
  for (;;) {
    const results = await drainOnce(config, dependencies);
    const standing = results.length === 1 && results[0].operation_id === null ? results[0] : null;
    for (const result of results) {
      // Print an unchanged enrollment state once, not every poll.
      if (standing && JSON.stringify(standing) === JSON.stringify(lastStanding)) continue;
      process.stdout.write(
        `${JSON.stringify({ schema: "company_os.bead_outbox_worker.v1", ...result })}\n`,
      );
    }
    lastStanding = standing;
    await delay(standing ? Math.max(config.intervalMs, ENROLLMENT_POLL_MS) : config.intervalMs);
  }
}

function identityStanding(config) {
  if (config.principalToken) return "break_glass_principal_token";
  try {
    const store = JSON.parse(readFileSync(config.storePath, "utf8"));
    if (store?.credentials) return "enrolled";
    if (store?.pending) return "enrollment_pending";
  } catch {}
  return "not_enrolled";
}

async function main() {
  const config = resolveWorkerConfig();
  if (process.argv.includes("--config-check")) {
    process.stdout.write(
      `${JSON.stringify({
        schema: "company_os.bead_outbox_worker.config.v1",
        company_id: config.companyId,
        api_base: config.apiBase,
        actor: config.actor,
        interval_ms: config.intervalMs,
        batch_size: config.limit,
        reconcile_grace_ms: config.reconcileGraceMs,
        identity: identityStanding(config),
        identity_file: config.storePath,
        executor_token_present: true,
        bearer_token_present: Boolean(config.bearerToken),
      })}\n`,
    );
    return;
  }
  if (process.argv.includes("--once")) {
    const results = await drainOnce(config);
    process.stdout.write(
      `${JSON.stringify({ schema: "company_os.bead_outbox_worker.once.v1", results })}\n`,
    );
    return;
  }
  await watch(config);
}

if (resolve(process.argv[1] || "") === fileURLToPath(import.meta.url)) {
  main().catch((error) => {
    process.stderr.write(
      `company-os-beads-outbox-worker: ${error instanceof Error ? error.message : String(error)}\n`,
    );
    process.exitCode = 1;
  });
}
