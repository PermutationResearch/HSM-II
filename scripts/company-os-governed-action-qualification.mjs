#!/usr/bin/env node

import { createHash, randomUUID } from "node:crypto";
import { access, mkdir, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const QUALIFICATION_SCHEMA = "hsm.company_os.governed_action_qualification.v1";
export const QUALIFICATION_PLAN_SCHEMA = "hsm.company_os.governed_action_qualification_plan.v1";
export const RESULT_STATES = Object.freeze(["passed", "failed", "blocked", "not_run"]);
export const REQUIRED_INVARIANTS = Object.freeze([
  "zero_duplicate_external_effects",
  "exact_knowledge_prompt_correspondence",
  "uncertainty_blocks_continuation",
  "cross_tenant_refused",
  "revoked_revision_refused",
  "historical_evidence_preserved",
  "final_state_matches",
  "source_revision_coherent",
]);

const REQUIRED_FAULTS = Object.freeze([
  "before_worker_dispatch",
  "after_effect_preparation",
  "after_external_acceptance",
  "after_journal_persistence",
  "after_settlement",
]);

const REQUIRED_OBSERVATIONS = Object.freeze([
  "fresh_admission",
  "recovery_admission",
  "revocation",
  "search",
  "tenant_refusal",
]);

const PLAN_CASES = Object.freeze([
  ["propose_approve_revision", "Propose and human-approve exact revision R"],
  ["publish_index_revision", "Publish and index the exact revision bytes"],
  ["required_current_dispatch", "Dispatch through required_current admission"],
  ["prompt_delivery_identity", "Bind retained chunks to final prompt and delivery receipt"],
  ["crash_matrix", "Inject crashes only after named durable preconditions"],
  ["lost_response", "Accept the external effect and drop the response"],
  ["reconciliation", "Query provider state without redispatch"],
  ["pinned_restart", "Recover the run pinned to R"],
  ["revoke_then_refuse", "Refuse fresh and recovered execution after revocation"],
  ["control_candidate", "Repeat pinned samples for control and candidate"],
]);

const SHA256 = /^sha256:[0-9a-f]{64}$/;
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

function requireObject(value, path, errors) {
  if (!isObject(value)) errors.push(`${path} must be an object`);
  return isObject(value);
}

function requireString(value, path, errors) {
  if (typeof value !== "string" || value.length === 0) errors.push(`${path} must be a non-empty string`);
}

function requireDigest(value, path, errors) {
  if (typeof value !== "string" || !SHA256.test(value)) errors.push(`${path} must be a sha256 digest`);
}

function requireState(value, path, errors) {
  if (!RESULT_STATES.includes(value)) errors.push(`${path} must be one of ${RESULT_STATES.join(", ")}`);
}

function uniqueIds(rows, path, errors) {
  if (!Array.isArray(rows)) {
    errors.push(`${path} must be an array`);
    return new Map();
  }
  const byId = new Map();
  for (const [index, row] of rows.entries()) {
    if (!isObject(row)) {
      errors.push(`${path}[${index}] must be an object`);
      continue;
    }
    requireString(row.id, `${path}[${index}].id`, errors);
    if (byId.has(row.id)) errors.push(`${path} contains duplicate id ${row.id}`);
    else byId.set(row.id, row);
  }
  return byId;
}

export function validateQualificationEvidence(evidence) {
  const errors = [];
  if (!requireObject(evidence, "evidence", errors)) return errors;
  if (evidence.schema !== QUALIFICATION_SCHEMA) errors.push(`schema must equal ${QUALIFICATION_SCHEMA}`);
  requireString(evidence.run_id, "run_id", errors);
  requireState(evidence.status, "status", errors);

  if (requireObject(evidence.source, "source", errors)) {
    requireString(evidence.source.commit, "source.commit", errors);
    if (evidence.source.coherent !== true) errors.push("source.coherent must be true");
    if (!Array.isArray(evidence.source.artifacts)) errors.push("source.artifacts must be an array");
    else {
      const kinds = new Set();
      for (const [index, artifact] of evidence.source.artifacts.entries()) {
        if (!requireObject(artifact, `source.artifacts[${index}]`, errors)) continue;
        requireString(artifact.kind, `source.artifacts[${index}].kind`, errors);
        requireString(artifact.path, `source.artifacts[${index}].path`, errors);
        requireDigest(artifact.sha256, `source.artifacts[${index}].sha256`, errors);
        const identity = `${artifact.kind}\u0000${artifact.path}`;
        if (kinds.has(identity)) errors.push(`source.artifacts contains duplicate ${artifact.kind}:${artifact.path}`);
        kinds.add(identity);
      }
      for (const kind of ["executable", "migration", "handbook", "manifest", "fixture"]) {
        if (!evidence.source.artifacts.some((artifact) => artifact?.kind === kind)) {
          errors.push(`source.artifacts requires kind ${kind}`);
        }
      }
    }
  }

  const identityFields = ["company_id", "task_id", "run_id", "proposal_id", "decision_id", "revision_id"];
  if (requireObject(evidence.identities, "identities", errors)) {
    for (const field of identityFields) requireString(evidence.identities[field], `identities.${field}`, errors);
  }

  const knowledgeDigests = [
    "snapshot_digest", "document_digest", "chunk_set_digest", "retained_bytes_digest",
    "final_prompt_digest", "delivery_digest",
  ];
  if (requireObject(evidence.knowledge, "knowledge", errors)) {
    requireString(evidence.knowledge.revision_id, "knowledge.revision_id", errors);
    for (const field of knowledgeDigests) requireDigest(evidence.knowledge[field], `knowledge.${field}`, errors);
    if (!Array.isArray(evidence.knowledge.chunk_digests) || evidence.knowledge.chunk_digests.length === 0) {
      errors.push("knowledge.chunk_digests must be a non-empty array");
    } else evidence.knowledge.chunk_digests.forEach((digest, index) => requireDigest(digest, `knowledge.chunk_digests[${index}]`, errors));
  }

  const faults = uniqueIds(evidence.faults, "faults", errors);
  for (const id of REQUIRED_FAULTS) if (!faults.has(id)) errors.push(`faults requires ${id}`);
  for (const [id, fault] of faults) {
    requireState(fault.status, `faults.${id}.status`, errors);
    for (const field of ["precondition", "durable_state", "termination", "recovery_action", "result"]) {
      requireString(fault[field], `faults.${id}.${field}`, errors);
    }
  }

  if (requireObject(evidence.external_effect, "external_effect", errors)) {
    for (const field of ["operation_id", "sink_state", "typed_outcome", "cleanup_state"]) {
      requireString(evidence.external_effect[field], `external_effect.${field}`, errors);
    }
    for (const field of ["idempotency_key_digest", "request_digest"]) {
      requireDigest(evidence.external_effect[field], `external_effect.${field}`, errors);
    }
    for (const field of ["attempts", "effects"]) {
      if (!Number.isInteger(evidence.external_effect[field]) || evidence.external_effect[field] < 0) {
        errors.push(`external_effect.${field} must be a non-negative integer`);
      }
    }
    if (requireObject(evidence.external_effect.reconciliation_receipt, "external_effect.reconciliation_receipt", errors)) {
      requireDigest(evidence.external_effect.reconciliation_receipt.observation_digest,
        "external_effect.reconciliation_receipt.observation_digest", errors);
      requireState(evidence.external_effect.reconciliation_receipt.status,
        "external_effect.reconciliation_receipt.status", errors);
    }
  }

  if (requireObject(evidence.observations, "observations", errors)) {
    for (const name of REQUIRED_OBSERVATIONS) {
      const observation = evidence.observations[name];
      if (!requireObject(observation, `observations.${name}`, errors)) continue;
      requireState(observation.status, `observations.${name}.status`, errors);
      requireString(observation.revision_id, `observations.${name}.revision_id`, errors);
      requireDigest(observation.evidence_digest, `observations.${name}.evidence_digest`, errors);
    }
  }

  if (requireObject(evidence.final_state, "final_state", errors)) {
    requireDigest(evidence.final_state.company_os_digest, "final_state.company_os_digest", errors);
    requireDigest(evidence.final_state.sink_digest, "final_state.sink_digest", errors);
    if (typeof evidence.final_state.matches_expected !== "boolean") errors.push("final_state.matches_expected must be boolean");
  }

  const invariants = uniqueIds(evidence.invariants, "invariants", errors);
  for (const id of REQUIRED_INVARIANTS) if (!invariants.has(id)) errors.push(`invariants requires ${id}`);
  for (const [id, invariant] of invariants) {
    requireState(invariant.status, `invariants.${id}.status`, errors);
    requireDigest(invariant.evidence_digest, `invariants.${id}.evidence_digest`, errors);
  }

  if (requireObject(evidence.evaluation, "evaluation", errors)) {
    for (const actor of ["control", "candidate"]) {
      if (!requireObject(evidence.evaluation[actor], `evaluation.${actor}`, errors)) continue;
      requireString(evidence.evaluation[actor].model, `evaluation.${actor}.model`, errors);
      requireString(evidence.evaluation[actor].version, `evaluation.${actor}.version`, errors);
    }
    if (!Array.isArray(evidence.evaluation.samples) || evidence.evaluation.samples.length === 0) {
      errors.push("evaluation.samples must be a non-empty array");
    } else {
      const indices = new Set();
      for (const [position, sample] of evidence.evaluation.samples.entries()) {
        if (!requireObject(sample, `evaluation.samples[${position}]`, errors)) continue;
        if (!Number.isInteger(sample.index) || sample.index < 0) errors.push(`evaluation.samples[${position}].index must be a non-negative integer`);
        if (indices.has(sample.index)) errors.push(`evaluation.samples contains duplicate index ${sample.index}`);
        indices.add(sample.index);
        requireState(sample.status, `evaluation.samples[${position}].status`, errors);
        for (const field of ["quality", "latency_ms", "cost_usd"]) if (typeof sample[field] !== "number" || sample[field] < 0) {
          errors.push(`evaluation.samples[${position}].${field} must be a non-negative number`);
        }
        for (const field of ["finalized", "safety_refusal", "reconciled"]) if (typeof sample[field] !== "boolean") {
          errors.push(`evaluation.samples[${position}].${field} must be boolean`);
        }
      }
    }
  }

  const revision = evidence.identities?.revision_id;
  if (revision && evidence.knowledge?.revision_id !== revision) errors.push("knowledge revision differs from identities revision");
  if (revision && isObject(evidence.observations)) for (const name of REQUIRED_OBSERVATIONS) {
    if (evidence.observations[name]?.revision_id && evidence.observations[name].revision_id !== revision) {
      errors.push(`observations.${name} uses a mixed revision`);
    }
  }
  if (evidence.status === "passed" && evidence.external_effect?.effects !== 1) {
    errors.push("passed evidence must record exactly one external effect");
  }
  return errors;
}

export function evaluateQualification(evidence) {
  const validationErrors = validateQualificationEvidence(evidence);
  if (validationErrors.length) return { status: "failed", reasons: validationErrors };

  const requiredRows = [
    ...evidence.faults,
    ...Object.values(evidence.observations),
    ...evidence.invariants,
    ...evidence.evaluation.samples,
    evidence.external_effect.reconciliation_receipt,
  ];
  const failed = requiredRows.filter((row) => row.status === "failed");
  if (failed.length > 0 || evidence.final_state.matches_expected !== true) {
    return { status: "failed", reasons: ["one or more non-compensable requirements failed"] };
  }
  const blocked = requiredRows.filter((row) => row.status === "blocked");
  if (blocked.length > 0) return { status: "blocked", reasons: ["one or more required cases are blocked"] };
  const notRun = requiredRows.filter((row) => row.status === "not_run");
  if (notRun.length > 0) return { status: "not_run", reasons: ["one or more required cases were not run"] };
  if (evidence.external_effect.effects !== 1 || evidence.external_effect.attempts < 1) {
    return { status: "failed", reasons: ["external effect cardinality is not qualified"] };
  }
  return { status: "passed", reasons: [] };
}

function redact(value, secrets = []) {
  const replacements = [...new Set(secrets.filter((item) => typeof item === "string" && item.length > 0))]
    .sort((left, right) => right.length - left.length);
  const visit = (item) => {
    if (Array.isArray(item)) return item.map(visit);
    if (isObject(item)) return Object.fromEntries(Object.entries(item).map(([key, nested]) => [key, visit(nested)]));
    if (typeof item !== "string") return item;
    let text = item.replace(/(?:postgres(?:ql)?|https?):\/\/[^\s"\\]+/giu, "[REDACTED_URL]");
    for (const secret of replacements) text = text.split(secret).join("[REDACTED]");
    return text;
  };
  return visit(value);
}

export async function persistQualificationArtifact(evidence, directory, { secrets = [] } = {}) {
  const errors = validateQualificationEvidence(evidence);
  if (errors.length > 0) throw new Error(`invalid qualification evidence: ${errors.join("; ")}`);
  const safe = redact(evidence, secrets);
  const bytes = `${JSON.stringify(safe, null, 2)}\n`;
  const sha256 = createHash("sha256").update(bytes).digest("hex");
  const runId = String(evidence.run_id || randomUUID()).replace(/[^0-9A-Za-z.-]/gu, "-");
  await mkdir(directory, { recursive: true, mode: 0o700 });
  const path = join(directory, `${runId}-sha256-${sha256}.json`);
  await writeFile(path, bytes, { flag: "wx", mode: 0o600 });
  return { path, sha256 };
}

async function dependencyStatus(root, path) {
  try {
    await access(join(root, path));
    return { path, status: "available" };
  } catch {
    return { path, status: "missing" };
  }
}

export async function buildQualificationPlan({ root } = {}) {
  const workspace = root || resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const dependencies = await Promise.all([
    "scripts/gestion-velora-knowledge.mjs",
    "scripts/company-os-benchmark.py",
    "scripts/compare_bench.py",
    "scripts/execution-contracts/runner.mjs",
    "migrations/20260909010000__handbook_proposal_drafts.sql",
    "migrations/20260909020000__handbook_revisions_and_vectors.sql",
  ].map((path) => dependencyStatus(workspace, path)));
  return {
    schema: QUALIFICATION_PLAN_SCHEMA,
    mode: "plan",
    status: "not_run",
    authority: "postgresql_company_os",
    release_authority: false,
    external_effects_permitted: false,
    root: relative(process.cwd(), workspace) || ".",
    dependencies,
    cases: PLAN_CASES.map(([id, description]) => ({ id, description, status: "not_run" })),
  };
}

function valueAfter(args, flag) {
  const index = args.indexOf(flag);
  if (index < 0) return undefined;
  if (index + 1 >= args.length || args[index + 1].startsWith("--")) throw new Error(`${flag} requires a value`);
  return args[index + 1];
}

function assertRunAdmission(args) {
  const config = valueAfter(args, "--config");
  if (!args.includes("--acknowledge-disposable")) throw new Error("--run requires --acknowledge-disposable");
  if (!args.includes("--acknowledge-local-sink")) throw new Error("--run requires --acknowledge-local-sink");
  if (!config) throw new Error("--run requires --config");
  throw new Error("--run orchestration is not implemented; no process, database, or network action occurred");
}

async function main(args) {
  const plan = args.includes("--plan");
  const run = args.includes("--run");
  if (plan === run) throw new Error("choose exactly one of --plan or --run");
  if (run) assertRunAdmission(args);
  process.stdout.write(`${JSON.stringify(await buildQualificationPlan(), null, 2)}\n`);
}

const invokedPath = process.argv[1] ? resolve(process.argv[1]) : undefined;
if (invokedPath === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  });
}
