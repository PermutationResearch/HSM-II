#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  closeSync,
  constants,
  fstatSync,
  lstatSync,
  openSync,
  readFileSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, isAbsolute, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  apiRequest,
  executorCall,
  resolveWorkerConfig,
} from "./company-os-beads-outbox-worker.mjs";
import { createWorkerIdentity } from "./lib/beads-outbox-worker-identity.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
// Isolated proof runtimes may bind a tenant workspace outside this checkout.
// Keep Beads/git commands rooted at the repository while making the expected
// Company OS workspace explicit and tenant-scoped.
const workspaceRoot = resolve(process.env.HSM_COMPANY_OS_WORKSPACE_ROOT || root);
const bindingPath = resolve(
  process.env.HSM_BR_BV_BINDING_FILE || resolve(root, ".env.br-bv.local"),
);
const brBase = ["--no-auto-flush", "--no-auto-import"];

function runJson(command, args) {
  return JSON.parse(
    execFileSync(command, args, {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
    }),
  );
}

function rows(value) {
  return Array.isArray(value) ? value : (value?.issues ?? value?.items ?? value?.tasks ?? []);
}

function canonicalJson(value) {
  if (value === null || typeof value === "string" || typeof value === "boolean") {
    return JSON.stringify(value);
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value))
      throw new Error("canonical Beads evidence contains a non-finite number");
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value && typeof value === "object") {
    const entries = Object.entries(value)
      .filter(([, nested]) => nested !== undefined)
      .sort(([left], [right]) => left.localeCompare(right));
    return `{${entries.map(([key, nested]) => `${JSON.stringify(key)}:${canonicalJson(nested)}`).join(",")}}`;
  }
  throw new Error(`unsupported canonical Beads evidence type: ${typeof value}`);
}

function sha256Canonical(value) {
  return createHash("sha256").update(canonicalJson(value)).digest("hex");
}

function sortCanonicalRows(inputRows) {
  return [...inputRows].sort((left, right) =>
    canonicalJson(left).localeCompare(canonicalJson(right)),
  );
}

const BEADS_PRIORITY_DECIMAL_PLACES = 5;

function normalizeBeadsPriorityAnalytics(value) {
  if (typeof value === "number") {
    if (!Number.isFinite(value))
      throw new Error("Beads priority analytics contain a non-finite number");
    return Number(value.toFixed(BEADS_PRIORITY_DECIMAL_PLACES));
  }
  if (Array.isArray(value)) return value.map(normalizeBeadsPriorityAnalytics);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value)
        .filter(([key]) => key !== "computed_at")
        .map(([key, nested]) => [key, normalizeBeadsPriorityAnalytics(nested)]),
    );
  }
  return value;
}

export function canonicalBeadsSnapshotDigest(issues) {
  if (!Array.isArray(issues)) throw new Error("canonical Beads issues must be an array");
  return sha256Canonical(sortCanonicalRows(issues));
}

export function beadsEpochSourceRevision(snapshotDigest, epochDigest) {
  for (const [name, digest] of Object.entries({ snapshotDigest, epochDigest })) {
    if (!/^[0-9a-f]{64}$/.test(digest ?? "")) throw new Error(`${name} must be a SHA-256 digest`);
  }
  return `beads-snapshot-sha256:${snapshotDigest};epoch-sha256:${epochDigest}`;
}

export async function readStableBeadsEpoch({
  readFullSnapshot,
  readReadyIssues,
  readPriorities,
  readGates,
  projectionScopeLabel = null,
  maxAttempts = 3,
}) {
  for (const reader of [readFullSnapshot, readReadyIssues, readPriorities, readGates]) {
    if (typeof reader !== "function") throw new Error("stable Beads epoch requires every reader");
  }
  if (!Number.isSafeInteger(maxAttempts) || maxAttempts <= 0) {
    throw new Error("stable Beads epoch maxAttempts must be a positive integer");
  }
  if (
    projectionScopeLabel !== null &&
    (typeof projectionScopeLabel !== "string" ||
      !/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(projectionScopeLabel))
  ) {
    throw new Error("projectionScopeLabel must be a bounded exact Beads label");
  }

  const observe = async () => {
    const allIssues = rows(await readFullSnapshot());
    const issues =
      projectionScopeLabel === null
        ? allIssues
        : allIssues.filter(
            (issue) => Array.isArray(issue?.labels) && issue.labels.includes(projectionScopeLabel),
          );
    const scopedIssueIds = new Set(issues.map((issue) => issue.id));
    const readyIssues = rows(await readReadyIssues()).filter(
      (issue) => projectionScopeLabel === null || scopedIssueIds.has(issue.id),
    );
    // `bv --robot-priority` performs parallel floating-point graph analytics.
    // Its semantically identical runs can differ in the eighth decimal place,
    // and embeds a fresh `computed_at` timestamp in every recommendation.
    // Neither may make a stable Beads epoch impossible. Preserve five
    // decimal places for projection evidence while still detecting material
    // score, confidence, weight, ordering, and structural changes.
    const priorities = rows(await readPriorities())
      .filter((entry) => projectionScopeLabel === null || scopedIssueIds.has(entry.issue_id))
      .map(normalizeBeadsPriorityAnalytics);
    const gatesByIssue = {};
    for (const issue of sortCanonicalRows(issues)) {
      if (!issue?.id) throw new Error("canonical Beads issue is missing id");
      gatesByIssue[issue.id] = sortCanonicalRows(rows(await readGates(issue)));
    }
    const normalized = {
      issues: sortCanonicalRows(issues),
      readyIssues: sortCanonicalRows(readyIssues),
      priorities: sortCanonicalRows(priorities),
      gatesByIssue,
    };
    return {
      ...normalized,
      snapshotDigest: canonicalBeadsSnapshotDigest(normalized.issues),
      epochDigest: sha256Canonical(normalized),
    };
  };

  for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
    const before = await observe();
    const after = await observe();
    if (before.epochDigest === after.epochDigest) {
      return {
        snapshot: { scope: "all", complete: true, issues: after.issues },
        readyIssues: after.readyIssues,
        priorities: after.priorities,
        gatesByIssue: after.gatesByIssue,
        snapshotDigest: after.snapshotDigest,
        epochDigest: after.epochDigest,
        attempts: attempt,
      };
    }
  }
  throw new Error(`canonical Beads epoch changed during ${maxAttempts} observation attempts`);
}

// The binding is read, never written. It names the company and holds the host
// executor credential, so it must be a private file that nobody else can swap.
export function inspectBinding(path) {
  let fd;
  try {
    fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  } catch (error) {
    if (error.code === "ENOENT") return { ownerToken: false };
    throw new Error(`binding ${path} is unavailable or unsafe`);
  }
  try {
    const metadata = fstatSync(fd);
    if (
      !metadata.isFile() ||
      metadata.size > 64 * 1024 ||
      metadata.mode & 0o077 ||
      (process.getuid && metadata.uid !== process.getuid())
    ) {
      throw new Error(
        `binding ${path} must be a private regular file owned by this user (chmod 600)`,
      );
    }
    const text = readFileSync(fd, "utf8");
    for (const name of ["HSM_COMPANY_ID", "HSM_BEADS_OUTBOX_EXECUTOR_TOKEN"]) {
      const lines = text.split(/\r?\n/).filter((line) => line.trim().startsWith(`${name}=`));
      if (lines.length > 1 || lines.some((line) => !/^[A-Z_]+=[A-Za-z0-9._-]*[ \t]*$/.test(line))) {
        throw new Error(`binding ${path} needs one unquoted ${name} without a trailing comment`);
      }
    }
    return { ownerToken: /^HSM_PRINCIPAL_TOKEN=./m.test(text) };
  } finally {
    closeSync(fd);
  }
}

export function resolveSyncConfig(env = process.env) {
  if (inspectBinding(bindingPath).ownerToken) {
    process.stderr.write(
      `HSM_PRINCIPAL_TOKEN in ${bindingPath} is no longer used by the Beads projection; remove it.\n`,
    );
  }
  try {
    return resolveWorkerConfig({ ...env, HSM_BR_BV_BINDING_FILE: bindingPath }, root);
  } catch (error) {
    throw new Error(
      `${error.message}. Set HSM_COMPANY_ID and HSM_BEADS_OUTBOX_EXECUTOR_TOKEN in ${bindingPath}; ` +
        "see docs/company-os/GOVERNED_BEADS_OPERATIONS.md",
    );
  }
}

/** Requests signed by the outbox worker's enrolled identity, which this sync shares. */
export function createSyncClient(config, { identity, fetchImpl = fetch } = {}) {
  const worker =
    identity ??
    createWorkerIdentity({
      config,
      call: (cfg, path, body) => executorCall(cfg, path, body, fetchImpl),
    });
  const prefix = `/api/company/companies/${config.companyId}`;
  return {
    async requireEnrolled() {
      const standing = await worker.ensure();
      if (standing.state === "enrolled") return;
      const code = standing.user_code ? `; approve code ${standing.user_code}` : "";
      const error = new Error(
        `the Beads worker is not enrolled${code} in ${config.consoleUrl}/workspace/governance`,
      );
      error.name = "EnrollmentRequired";
      throw error;
    },
    request: (suffix, options = {}) =>
      worker.withAccess((principalToken) =>
        apiRequest(config, `${prefix}${suffix}`, { fetchImpl, ...options, principalToken }),
      ),
  };
}

/** Read-only: does this binding reach the right company and workspace, as the enrolled worker? */
export async function checkBinding({
  config,
  client = createSyncClient(config),
  expectedWorkspace = workspaceRoot,
}) {
  const result = {
    schema: "hsm.company_os.beads_binding_check.v2",
    status: "failed",
    principal: "unverified",
    workspace: "unverified",
    claim_boundary: "Worker identity and workspace only; no Bead, task or queue entry is touched.",
  };
  const fail = (check, error) => ({
    ...result,
    check,
    code: error.name === "EnrollmentRequired" ? "enrollment_required" : "request_failed",
    ...(error.status ? { http_status: error.status } : {}),
  });
  let session, envelope;
  try {
    session = await client.request("/work-packages/principal-session");
  } catch (error) {
    return fail("principal", error);
  }
  if (session?.ok !== true || session.company_id !== config.companyId || !session.principal) {
    return { ...result, check: "principal", code: "principal_session_mismatch" };
  }
  result.principal = "verified";
  try {
    envelope = await client.request("");
  } catch (error) {
    return fail("workspace", error);
  }
  const company = envelope?.company ?? envelope;
  if (
    company?.id !== config.companyId ||
    typeof company.hsmii_home !== "string" ||
    !isAbsolute(company.hsmii_home) ||
    resolve(company.hsmii_home) !== resolve(expectedWorkspace)
  ) {
    return { ...result, check: "workspace", code: "company_workspace_mismatch" };
  }
  return { ...result, workspace: "verified", status: "verified" };
}

async function requestAllPages(request, path, key, limit) {
  const collected = [];
  for (let offset = 0; ; offset += limit) {
    const envelope = await request(`${path}?limit=${limit}&offset=${offset}`);
    const page = rows(envelope?.[key] ?? envelope);
    collected.push(...page);
    if (page.length < limit) return collected;
  }
}

function requiredSkill(issue) {
  const labels = new Set((issue.labels ?? []).map((label) => String(label).toLowerCase()));
  if ([...labels].some((label) => ["security", "governance", "sandbox"].includes(label)))
    return "security-engineering";
  if ([...labels].some((label) => ["console", "frontend", "ui", "ux"].includes(label)))
    return "frontend-design";
  if ([...labels].some((label) => ["docs", "documentation"].includes(label)))
    return "technical-writing";
  if ([...labels].some((label) => ["beads", "flywheel"].includes(label))) return "beads-operations";
  if ([...labels].some((label) => ["agent-runtime", "rust", "backend"].includes(label)))
    return "rust";
  return "hsm-ii-engineering";
}

export function worldRepairReference(issue, companyId) {
  const ref = issue?.external_ref;
  if (typeof ref !== "string" || !ref.startsWith("companyos-world-repair:")) return null;
  const match = /^companyos-world-repair:([0-9a-f-]{36}):([0-9a-f-]{36})$/.exec(ref);
  if (!match || match[1] !== companyId)
    throw new Error("refused malformed or cross-company world repair projection");
  return { companyId: match[1], episodeId: match[2] };
}

// World repair Beads never pass through here: their publication route creates
// their tasks with its own narrow capabilities.
export function projectionCapabilityRefs(issue) {
  const labels = Array.isArray(issue?.labels) ? issue.labels : [];
  return [
    { kind: "skill", ref: requiredSkill(issue) },
    { kind: "ticket", ref: issue.id },
    ...(labels.includes("company-os-auto") ? [{ kind: "mode", ref: "unattended" }] : []),
    ...labels.slice(0, 12).map((label) => ({ kind: "label", ref: label })),
  ];
}

export function canonicalBeadsGateRows(value) {
  if (Array.isArray(value)) return value;
  if (Array.isArray(value?.results)) return value.results;
  if (!Array.isArray(value?.gated_transitions))
    throw new Error("invalid canonical Beads gate response");
  const requirements = value.gated_transitions.flatMap((transition) =>
    transition.gates.map((gate) => ({
      gate: gate.gate,
      passed: gate.satisfied === true,
      from_status: transition.from,
      to_status: transition.to,
      source: "required_transition",
    })),
  );
  const latest = new Map();
  for (const gate of value.history ?? []) {
    if (gate.from_status !== value.current_status || gate.to_status === "closed") continue;
    const key = `${gate.gate}:${gate.to_status}`;
    if (!latest.has(key) || latest.get(key).id < gate.id) latest.set(key, gate);
  }
  return [...requirements, ...latest.values(), ...(value.legacy_results ?? [])];
}

export function canonicalGateSummary(gates) {
  const allRows = Array.isArray(gates) ? gates : [];
  const closeRows = allRows.filter((gate) => gate.to_status === "closed");
  const rows = allRows.filter((gate) => gate.to_status !== "closed");
  const passed = rows.filter((gate) => gate?.passed === true).length;
  const failed = rows.filter((gate) => gate?.passed === false).length;
  return {
    status: failed > 0 ? "failing" : rows.length > 0 ? "passing" : "not_recorded",
    // Claim eligibility consumes these two canonical fields. An issue with no
    // required gates is vacuously eligible; any recorded failing gate blocks.
    all_required_passed: failed === 0,
    critical: failed,
    passed,
    failed,
    total: rows.length,
    ...(closeRows.length
      ? {
          closure: {
            all_required_passed: closeRows.every((gate) => gate.passed === true),
            required: closeRows.length,
            passed: closeRows.filter((gate) => gate.passed === true).length,
          },
        }
      : {}),
  };
}

const PROJECTION = "canonical_br_bv_opener";
const WORLD_REPAIR = "world_repair";
const APPLY_BATCH = 50;
const ENDED_STATES = new Set(["done", "closed", "cancelled"]);
const OUT_OF_STEP = new Set(["deferred", "held", "refused"]);

/** What this sync reports about one Bead. The server alone decides what it means for a task. */
export function beadFacts(issue, readyIds) {
  return {
    bead_id: issue.id,
    status: issue.status,
    ready: readyIds.has(issue.id),
    updated_at: issue.updated_at,
    title: `${issue.id}: ${issue.title}`,
    specification: [
      `Canonical Bead: ${issue.id}`,
      issue.description || "",
      issue.acceptance_criteria ? `Acceptance: ${issue.acceptance_criteria}` : "",
      "This Company OS row is a selector projection; br remains engineering task authority.",
    ]
      .filter(Boolean)
      .join("\n\n"),
    priority: 100 - Math.max(0, Number(issue.priority ?? 4)) * 10,
    capability_refs: projectionCapabilityRefs(issue),
  };
}

/** A linked Bead missing from the ledger read means the read is incomplete, not that the Bead ended. */
export function requireLinkedBeads(issues, links) {
  const known = new Set(issues.map((issue) => issue.id));
  const missing = links.find((link) => link.provenance === PROJECTION && !known.has(link.bead_id));
  if (missing)
    throw new Error(`canonical full Beads snapshot is missing linked issue ${missing.bead_id}`);
}

export async function applyProjection({
  request,
  issues,
  readyIds,
  reconciliationId,
  sourceRevision,
}) {
  const outcomes = [];
  for (let start = 0; start < issues.length; start += APPLY_BATCH) {
    const beads = issues
      .slice(start, start + APPLY_BATCH)
      .map((issue) => beadFacts(issue, readyIds));
    const applied = await request("/beads/projection/apply", {
      method: "POST",
      body: { reconciliation_id: reconciliationId, source_revision: sourceRevision, beads },
    });
    const answered = new Set((applied?.outcomes ?? []).map((outcome) => outcome.bead_id));
    const silent = beads.find((bead) => !answered.has(bead.bead_id));
    if (silent) throw new Error(`Company OS returned no projection outcome for ${silent.bead_id}`);
    outcomes.push(...applied.outcomes);
  }
  return outcomes;
}

/**
 * Which tasks get fresh Bead evidence. A task that is out of step gets none, so
 * nothing is claimed on it. An ended task gets some only while its Bead has no
 * live one, so the live task's evidence is always the latest.
 */
export function evidenceTasks(outcomes, links) {
  const byBead = new Map();
  for (const { bead_id: bead, task_id: task, state, outcome } of outcomes) {
    if (!task || OUT_OF_STEP.has(outcome)) continue;
    byBead.set(bead, [...(byBead.get(bead) ?? []), { task, live: !ENDED_STATES.has(state) }]);
  }
  const selected = [...byBead].flatMap(([bead, tasks]) => {
    const live = tasks.filter((entry) => entry.live);
    return (live.length > 0 ? live : tasks).map(({ task }) => ({ beadId: bead, taskId: task }));
  });
  const repairs = links
    .filter((link) => link.provenance === WORLD_REPAIR)
    .map((link) => ({ beadId: link.bead_id, taskId: link.task_id }));
  return [...selected, ...repairs];
}

/** Health may only show success when every task follows its Bead. */
export function requireProjectionInStep(outcomes) {
  const drift = outcomes.filter((entry) => OUT_OF_STEP.has(entry.outcome));
  if (drift.length === 0) return;
  const reasons = {};
  for (const { outcome, reason } of drift) {
    const key = `${outcome}:${reason ?? "unknown"}`;
    reasons[key] = (reasons[key] ?? 0) + 1;
  }
  const error = new Error(
    `Beads projection left ${drift.length} item(s) out of step: ${JSON.stringify(reasons)}`,
  );
  error.name = "ProjectionDriftError";
  error.projectionSummary = { unresolvedProjectionDrift: drift.length, reasons };
  throw error;
}

export async function runBoundedPeriodic({
  iterations,
  intervalMs,
  runOnce,
  continueOnError = false,
  onError = () => {},
  sleep = (milliseconds) => new Promise((resolveSleep) => setTimeout(resolveSleep, milliseconds)),
}) {
  if (!Number.isSafeInteger(iterations) || iterations <= 0) {
    throw new Error("periodic iterations must be a finite positive integer");
  }
  if (!Number.isSafeInteger(intervalMs) || intervalMs <= 0) {
    throw new Error("periodic intervalMs must be a positive integer");
  }
  if (typeof runOnce !== "function") throw new Error("periodic runOnce must be a function");

  const results = [];
  for (let iteration = 0; iteration < iterations; iteration += 1) {
    // Awaiting each complete run before sleeping is the in-process overlap fence.
    try {
      results.push(await runOnce());
    } catch (error) {
      if (!continueOnError) throw error;
      onError(error, iteration);
      results.push(null);
    }
    if (iteration + 1 < iterations) await sleep(intervalMs);
  }
  return results;
}

function processIsAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error?.code !== "ESRCH";
  }
}

export function acquireSyncProcessLock(
  lockPath,
  { pid = process.pid, isProcessAlive = processIsAlive } = {},
) {
  for (let attempt = 0; attempt < 2; attempt += 1) {
    try {
      const descriptor = openSync(lockPath, "wx", 0o600);
      writeFileSync(descriptor, `${pid}\n`, "utf8");
      closeSync(descriptor);
      return () => {
        try {
          if (readFileSync(lockPath, "utf8").trim() === String(pid)) unlinkSync(lockPath);
        } catch (error) {
          if (error?.code !== "ENOENT") throw error;
        }
      };
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
      const metadata = lstatSync(lockPath);
      if (metadata.isSymbolicLink() || !metadata.isFile()) {
        throw new Error(`refusing unsafe Beads sync lock: ${lockPath}`);
      }
      const owner = Number(readFileSync(lockPath, "utf8").trim());
      if (!Number.isSafeInteger(owner) || owner <= 0 || isProcessAlive(owner)) {
        throw new Error(`another Beads projection sync owns ${lockPath}`);
      }
      unlinkSync(lockPath);
    }
  }
  throw new Error(`could not acquire Beads projection sync lock: ${lockPath}`);
}

export function projectionSyncLockPath(selectedBindingPath) {
  return `${resolve(selectedBindingPath)}.sync.lock`;
}

async function readLedger() {
  return readStableBeadsEpoch({
    projectionScopeLabel: process.env.HSM_BR_BV_PROJECTION_SCOPE_LABEL || null,
    readFullSnapshot: () => runJson("br", [...brBase, "list", "--all", "--json"]),
    readReadyIssues: () => runJson("br", [...brBase, "ready", "--json"]),
    readPriorities: () =>
      runJson("bv", ["--robot-priority", "--format", "json"]).recommendations ?? [],
    readGates: (issue) =>
      canonicalBeadsGateRows(runJson("br", [...brBase, "gate", "list", issue.id, "--robot"])),
  });
}

export async function syncOnce({
  config,
  client = createSyncClient(config),
  trigger = "startup",
  readEpoch = readLedger,
  expectedWorkspace = workspaceRoot,
}) {
  await client.requireEnrolled();
  const reconciliationId = randomUUID();
  const record = (eventType, { sourceRevision = null, summary = {}, errorClass = null } = {}) =>
    client.request("/flywheel/projection-reconciliation-events", {
      method: "POST",
      body: {
        reconciliation_id: reconciliationId,
        event_type: eventType,
        source_revision: sourceRevision,
        summary,
        error_class: errorClass,
      },
    });
  await record("started", { summary: { trigger } });
  try {
    const { sourceRevision, summary } = await project({
      config,
      client,
      readEpoch,
      reconciliationId,
      expectedWorkspace,
    });
    await record("succeeded", { sourceRevision, summary });
    return summary;
  } catch (error) {
    const errorClass = String(error?.name || "Error")
      .replace(/[^A-Za-z0-9_.:-]/g, "_")
      .slice(0, 128);
    await record("failed", {
      errorClass,
      summary: { ...error?.projectionSummary, retryable: true },
    }).catch((failure) =>
      process.stderr.write(
        `Could not persist Beads projection failure health: ${failure.message}\n`,
      ),
    );
    throw error;
  }
}

async function project({ config, client, readEpoch, reconciliationId, expectedWorkspace }) {
  const { request } = client;
  const { companyId } = config;
  const envelope = await request("");
  const company = envelope.company ?? envelope;
  if (company.hsmii_home && resolve(company.hsmii_home) !== resolve(expectedWorkspace)) {
    throw new Error(
      `bound company workspace is ${company.hsmii_home}, expected ${expectedWorkspace}`,
    );
  }

  const epoch = await readEpoch();
  const { issues } = epoch.snapshot;
  const sourceRevision = beadsEpochSourceRevision(epoch.snapshotDigest, epoch.epochDigest);
  const links = (await requestAllPages(request, "/beads/correlations", "correlations", 500)).filter(
    (link) => link.phase === "linked",
  );
  requireLinkedBeads(issues, links);

  const outcomes = await applyProjection({
    request,
    // The publication route owns creating and linking world repair tasks.
    issues: issues.filter((issue) => !worldRepairReference(issue, companyId)),
    readyIds: new Set(epoch.readyIssues.map((issue) => issue.id)),
    reconciliationId,
    sourceRevision,
  });

  const issueById = new Map(issues.map((issue) => [issue.id, issue]));
  const priorityById = new Map(epoch.priorities.map((entry) => [entry.issue_id, entry]));
  const capturedAt = new Date();
  const expiresAt = new Date(capturedAt.getTime() + 15 * 60 * 1000);
  let evidenceSnapshots = 0;
  for (const { beadId, taskId } of evidenceTasks(outcomes, links)) {
    const issue = issueById.get(beadId);
    if (!issue) continue;
    const graph = priorityById.get(beadId) ?? null;
    await request("/flywheel/bead-evidence", {
      method: "POST",
      body: {
        bead_id: beadId,
        task_id: taskId,
        canonical_status: issue.status,
        captured_at: capturedAt.toISOString(),
        expires_at: expiresAt.toISOString(),
        gate_summary: canonicalGateSummary(epoch.gatesByIssue[beadId] ?? []),
        capacity_summary: {
          source: "bv_priority",
          impact_score: graph?.impact_score ?? graph?.score ?? null,
          confidence: graph?.confidence ?? null,
          what_if: graph?.what_if ?? null,
        },
        // The API binds evidence to the exact complete snapshot + epoch.
        // `issue.updated_at` is already inside the snapshot digest and the
        // bead identity is a separate canonical field; suffixes would make
        // this no longer a verifiable epoch revision.
        source_revision: sourceRevision,
      },
    });
    evidenceSnapshots += 1;
  }
  // Everything in step is recorded before the rest fails the run.
  requireProjectionInStep(outcomes);

  const count = (kind) => outcomes.filter((entry) => entry.outcome === kind).length;
  return {
    sourceRevision,
    summary: {
      companyId,
      readyBeads: epoch.readyIssues.length,
      canonicalBeads: issues.length,
      createdTasks: count("created"),
      stateUpdates: count("moved"),
      evidenceSnapshots,
      unresolvedProjectionDrift: 0,
      canonicalSnapshotDigest: epoch.snapshotDigest,
      canonicalEpochDigest: epoch.epochDigest,
      canonicalEpochAttempts: epoch.attempts,
      codeRevision: `git:${execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).trim()}`,
    },
  };
}

function parseCliOptions(argv) {
  const options = { watch: false, intervalMs: null, iterations: null, checkBinding: false };
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === "--check-binding") {
      options.checkBinding = true;
    } else if (argument === "--watch") {
      options.watch = true;
    } else if (argument === "--interval-ms") {
      options.intervalMs = Number(argv[(index += 1)]);
    } else if (argument.startsWith("--interval-ms=")) {
      options.intervalMs = Number(argument.slice("--interval-ms=".length));
    } else if (argument === "--max-iterations") {
      options.iterations = Number(argv[(index += 1)]);
    } else if (argument.startsWith("--max-iterations=")) {
      options.iterations = Number(argument.slice("--max-iterations=".length));
    } else {
      throw new Error(`unknown argument: ${argument}`);
    }
  }
  if (
    options.checkBinding &&
    (options.watch || options.intervalMs !== null || options.iterations !== null)
  ) {
    throw new Error("--check-binding cannot run with synchronization or watch options");
  }
  if (options.watch && options.intervalMs === null) {
    throw new Error("--watch requires --interval-ms");
  }
  if (!options.watch && (options.intervalMs !== null || options.iterations !== null)) {
    throw new Error("--interval-ms and --max-iterations require --watch");
  }
  return options;
}

const invokedPath = process.argv[1] ? resolve(process.argv[1]) : "";
if (invokedPath === fileURLToPath(import.meta.url)) {
  const options = parseCliOptions(process.argv.slice(2));
  const config = resolveSyncConfig();
  const client = createSyncClient(config);
  if (options.checkBinding) {
    const result = await checkBinding({ config, client });
    process.stdout.write(`${JSON.stringify(result)}\n`);
    process.exit(result.status === "verified" ? 0 : 1);
  }
  const lockPath = projectionSyncLockPath(bindingPath);
  const releaseLock = acquireSyncProcessLock(lockPath);
  try {
    const runOnce = async () => {
      const summary = await syncOnce({
        config,
        client,
        trigger: options.watch ? "periodic" : "startup",
      });
      process.stdout.write(`${JSON.stringify(summary)}\n`);
    };
    if (options.watch) {
      await runBoundedPeriodic({
        iterations: options.iterations ?? Number.MAX_SAFE_INTEGER,
        intervalMs: options.intervalMs,
        runOnce,
        continueOnError: true,
        onError: (error) =>
          process.stderr.write(`Beads projection sync failed closed; retrying: ${error.message}\n`),
      });
    } else {
      await runOnce();
    }
  } catch (error) {
    process.stderr.write(`Beads projection sync failed closed: ${error.message}\n`);
    process.exitCode = 1;
  } finally {
    releaseLock();
  }
}
