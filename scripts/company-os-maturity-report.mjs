#!/usr/bin/env node

import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, relative, resolve, sep } from "node:path";
import { verifyAttestations } from "./company-os-maturity-attestation.mjs";

export const GATES_SCHEMA = "hsm.company_os.maturity_gates.v1";
export const EVIDENCE_SCHEMA = "hsm.company_os.maturity_evidence.v1";
export const REPORT_SCHEMA = "hsm.company_os.maturity_report.v1";
export const EXPECTED_GATE_IDS = [
  "customer_desktop_release",
  "approval_projection_coverage",
  "connector_lifecycle",
  "memory_capture_coverage",
  "memory_retrieval_quality",
  "eval_runtime_activation",
  "trace_skill_policy_promotion",
  "harness_broker_conformance",
  "integrity_quality_separation",
];

function fail(message) {
  throw new Error(message);
}

function digest(bytes) {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

function readJson(path, label) {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch (error) {
    fail(`${label} is missing or invalid JSON: ${path}: ${error.message}`);
  }
}

function parseInstant(value, label) {
  const milliseconds = Date.parse(value);
  if (!Number.isFinite(milliseconds)) fail(`${label} must be an RFC 3339 date-time`);
  return milliseconds;
}

function unexpectedKeys(value, allowed) {
  if (!value || typeof value !== "object" || Array.isArray(value)) return [];
  return Object.keys(value).filter((key) => !allowed.includes(key));
}

function validateManifest(manifest, rootDir) {
  if (manifest?.schema !== GATES_SCHEMA) fail(`maturity manifest schema must be ${GATES_SCHEMA}`);
  if (!Array.isArray(manifest.gates)) fail("maturity manifest gates must be an array");
  const ids = manifest.gates.map((gate) => gate?.id);
  if (JSON.stringify(ids) !== JSON.stringify(EXPECTED_GATE_IDS)) {
    fail(`maturity manifest must contain the canonical nine gates in order: ${EXPECTED_GATE_IDS.join(", ")}`);
  }
  if (new Set(ids).size !== ids.length) fail("maturity manifest gate ids must be unique");
  const baseline = manifest.release_baseline;
  if (typeof baseline?.capability_path !== "string" || !baseline.capability_path
    || !Array.isArray(baseline.required_ids) || baseline.required_ids.length === 0
    || baseline.required_ids.some((id) => typeof id !== "string" || !id)
    || new Set(baseline.required_ids).size !== baseline.required_ids.length) {
    fail("maturity manifest requires a nonempty, unique release baseline");
  }

  for (const gate of manifest.gates) {
    if (!gate.title || !gate.owner || !gate.truth || !gate.success_claim) fail(`${gate.id}: gate metadata is incomplete`);
    if (!["eliminate_gap", "productize_boundary", "preserve_architecture", "preserve_semantic_boundary"].includes(gate.disposition)) {
      fail(`${gate.id}: unsupported disposition ${gate.disposition}`);
    }
    if (!Number.isInteger(gate.freshness_hours) || gate.freshness_hours <= 0) fail(`${gate.id}: freshness_hours must be a positive integer`);
    if (!Array.isArray(gate.requirements) || gate.requirements.length === 0) fail(`${gate.id}: requirements must be non-empty`);
    const requirementIds = gate.requirements.map((requirement) => requirement?.id);
    if (requirementIds.some((id) => !id) || new Set(requirementIds).size !== requirementIds.length) {
      fail(`${gate.id}: requirement ids must be present and unique`);
    }
    if (!Array.isArray(gate.source_paths) || gate.source_paths.length === 0) fail(`${gate.id}: source_paths must be non-empty`);
    for (const sourcePath of gate.source_paths) {
      if (!existsSync(resolve(rootDir, sourcePath))) fail(`${gate.id}: declared source path is missing: ${sourcePath}`);
    }
  }
}

function capabilityBaselineErrors(manifest, root) {
  try {
    const capability = readJson(resolve(root, manifest.release_baseline.capability_path), "release capability baseline");
    const errors = [];
    if (capability.releaseGate !== "ready") errors.push("release capability baseline is not ready");
    if (!Array.isArray(capability.capabilities)) return ["release capability baseline inventory is missing"];
    for (const id of manifest.release_baseline.required_ids) {
      const matches = capability.capabilities.filter((item) => item?.id === id);
      if (matches.length !== 1 || matches[0].status !== "release-supported") {
        errors.push(`release baseline capability ${id} is missing, duplicated, or not release-supported`);
      }
    }
    for (const item of capability.capabilities) {
      if (item?.status === "must-prove") errors.push(`release baseline capability ${item.id} still lacks release evidence`);
      if (item?.status === "release-supported" && (!item.shellSurface || !Array.isArray(item.evidence) || !item.evidence.length)) {
        errors.push(`release baseline capability ${item.id} lacks a surface or evidence`);
      }
    }
    return errors;
  } catch (error) {
    return [error.message];
  }
}

function validateArtifact(artifact, evidenceDir, label) {
  const extras = unexpectedKeys(artifact, ["path", "sha256"]);
  if (extras.length > 0) return `${label}: unknown fields: ${extras.join(", ")}`;
  if (!artifact || typeof artifact.path !== "string" || artifact.path.length === 0) return `${label}: artifact path is missing`;
  if (!/^sha256:[0-9a-f]{64}$/.test(artifact.sha256 ?? "")) return `${label}: artifact digest is invalid`;
  if (isAbsolute(artifact.path)) return `${label}: artifact path must be relative to the evidence directory`;
  const artifactPath = resolve(evidenceDir, artifact.path);
  const relativeArtifactPath = relative(evidenceDir, artifactPath);
  if (relativeArtifactPath === ".." || relativeArtifactPath.startsWith(`..${sep}`)) {
    return `${label}: artifact path escapes the evidence directory`;
  }
  if (!existsSync(artifactPath)) return `${label}: artifact is missing: ${artifact.path}`;
  const resolvedPath = realpathSync(artifactPath);
  const resolvedRelative = relative(realpathSync(evidenceDir), resolvedPath);
  if (resolvedRelative === ".." || resolvedRelative.startsWith(`..${sep}`) || isAbsolute(resolvedRelative)) {
    return `${label}: artifact path escapes the evidence directory through a symlink`;
  }
  if (!statSync(resolvedPath).isFile()) return `${label}: artifact is not a regular file`;
  const actual = digest(readFileSync(artifactPath));
  if (actual !== artifact.sha256) return `${label}: artifact digest mismatch: ${artifact.path}`;
  return null;
}

function evaluateGate({ gate, evidence, evidenceError, evidencePath, evidenceDir, manifestDigest, subject, nowMs, trustedSigners }) {
  const reasons = [];
  const requiredIds = gate.requirements.map((requirement) => requirement.id);
  const requirements = requiredIds.map((id) => ({ id, status: "missing" }));

  if (!evidence) {
    reasons.push(evidenceError ?? `missing evidence: ${evidencePath}`);
    return { id: gate.id, title: gate.title, disposition: gate.disposition, owner: gate.owner, status: "fail", evidence_path: evidenceError ? evidencePath : null, reasons, requirements };
  }
  const evidenceExtras = unexpectedKeys(evidence, ["schema", "gate_id", "manifest_digest", "subject", "generated_at", "expires_at", "status", "checks", "provenance", "attestations"]);
  reasons.push(...verifyAttestations(evidence, trustedSigners));
  if (evidenceExtras.length > 0) reasons.push(`evidence contains unknown fields: ${evidenceExtras.join(", ")}`);
  if (evidence.schema !== EVIDENCE_SCHEMA) reasons.push(`evidence schema must be ${EVIDENCE_SCHEMA}`);
  if (evidence.gate_id !== gate.id) reasons.push(`evidence gate_id ${evidence.gate_id ?? "<missing>"} does not match ${gate.id}`);
  if (evidence.manifest_digest !== manifestDigest) reasons.push("evidence was produced for a different maturity manifest");
  if (!subject) reasons.push("release subject is missing; strict evidence must bind to an exact candidate");
  else if (evidence.subject !== subject) reasons.push(`evidence subject ${evidence.subject ?? "<missing>"} does not match ${subject}`);
  if (evidence.status !== "pass") reasons.push(`evidence status is ${evidence.status ?? "missing"}, not pass`);

  let generatedAt = Number.NaN;
  let expiresAt = Number.NaN;
  try { generatedAt = parseInstant(evidence.generated_at, `${gate.id}.generated_at`); } catch (error) { reasons.push(error.message); }
  try { expiresAt = parseInstant(evidence.expires_at, `${gate.id}.expires_at`); } catch (error) { reasons.push(error.message); }
  if (Number.isFinite(generatedAt) && generatedAt > nowMs) reasons.push("evidence generated_at is in the future");
  if (Number.isFinite(expiresAt) && expiresAt <= nowMs) reasons.push("evidence has expired");
  if (Number.isFinite(generatedAt) && nowMs - generatedAt > gate.freshness_hours * 60 * 60 * 1000) {
    reasons.push(`evidence exceeds the ${gate.freshness_hours}-hour freshness limit`);
  }
  if (Number.isFinite(generatedAt) && Number.isFinite(expiresAt) && expiresAt <= generatedAt) {
    reasons.push("evidence expires_at must be after generated_at");
  }

  const checks = Array.isArray(evidence.checks) ? evidence.checks : [];
  if (!Array.isArray(evidence.checks)) reasons.push("evidence checks must be an array");
  const checkIds = checks.map((check) => check?.id);
  if (new Set(checkIds).size !== checkIds.length) reasons.push("evidence check ids must be unique");
  const extras = checkIds.filter((id) => !requiredIds.includes(id));
  if (extras.length > 0) reasons.push(`evidence contains unknown checks: ${extras.join(", ")}`);

  for (const requirement of requirements) {
    const check = checks.find((candidate) => candidate?.id === requirement.id);
    if (!check) continue;
    const checkExtras = unexpectedKeys(check, ["id", "status", "summary", "artifacts", "evidence_kind"]);
    if (checkExtras.length > 0) reasons.push(`${requirement.id}: unknown fields: ${checkExtras.join(", ")}`);
    requirement.status = ["pass", "fail", "unknown"].includes(check.status) ? check.status : "unknown";
    if (check.status !== "pass") reasons.push(`${requirement.id}: status is ${check.status ?? "missing"}`);
    if (check.evidence_kind !== undefined && !["automated", "offline_fixture", "provider_sandbox", "live", "clean_machine"].includes(check.evidence_kind)) {
      reasons.push(`${requirement.id}: invalid evidence_kind`);
    }
    if (gate.id === "connector_lifecycle" && requirement.id === "provider_canary"
      && !["provider_sandbox", "live"].includes(check.evidence_kind)) {
      reasons.push("provider_canary: credentialed provider sandbox or live evidence is required; offline fixtures cannot establish support");
    }
    if (!Array.isArray(check.artifacts) || check.artifacts.length === 0) {
      reasons.push(`${requirement.id}: no proof artifacts`);
      continue;
    }
    for (const [index, artifact] of check.artifacts.entries()) {
      const artifactError = validateArtifact(artifact, evidenceDir, `${requirement.id}.artifacts[${index}]`);
      if (artifactError) reasons.push(artifactError);
    }
  }
  for (const requirement of requirements.filter((item) => item.status === "missing")) reasons.push(`${requirement.id}: required check is missing`);

  return {
    id: gate.id,
    title: gate.title,
    disposition: gate.disposition,
    owner: gate.owner,
    status: reasons.length === 0 ? "pass" : "fail",
    evidence_path: evidencePath,
    reasons,
    requirements,
  };
}

export function buildMaturityReport({
  rootDir = process.cwd(),
  manifestPath = "config/company-os-maturity-gates.v1.json",
  evidenceDir = null,
  subject = null,
  now = new Date(),
  trustedSigners = null,
} = {}) {
  const root = resolve(rootDir);
  const absoluteManifest = resolve(root, manifestPath);
  const manifestBytes = readFileSync(absoluteManifest);
  const manifest = JSON.parse(manifestBytes.toString("utf8"));
  validateManifest(manifest, root);
  // This registry is deployment-owned, never supplied by an evidence artifact.
  const signers = trustedSigners ?? readJson(resolve(root, "config/company-os-maturity-signers.v1.json"), "maturity signer registry").signers;
  if (!Array.isArray(signers)) fail("maturity signer registry signers must be an array");
  const manifestDigest = digest(manifestBytes);
  const absoluteEvidenceDir = resolve(root, evidenceDir ?? manifest.default_evidence_dir);
  const nowValue = now instanceof Date ? now : new Date(now);
  if (!Number.isFinite(nowValue.getTime())) fail("now must be a valid date-time");

  const gates = manifest.gates.map((gate) => {
    const evidencePath = resolve(absoluteEvidenceDir, `${gate.id}.json`);
    let evidence = null;
    let evidenceError = null;
    if (existsSync(evidencePath)) {
      try {
        evidence = JSON.parse(readFileSync(evidencePath, "utf8"));
      } catch (error) {
        evidenceError = `invalid evidence JSON: ${error.message}`;
      }
    }
    const verdict = evaluateGate({ gate, evidence, evidenceError, evidencePath, evidenceDir: absoluteEvidenceDir, manifestDigest, subject, nowMs: nowValue.getTime(), trustedSigners: signers });
    if (["customer_desktop_release", "approval_projection_coverage"].includes(gate.id)) {
      verdict.reasons.push(...capabilityBaselineErrors(manifest, root));
      if (verdict.reasons.length) verdict.status = "fail";
    }
    return verdict;
  });
  const pass = gates.filter((gate) => gate.status === "pass").length;
  return {
    schema: REPORT_SCHEMA,
    generated_at: nowValue.toISOString(),
    manifest: { path: relative(root, absoluteManifest), sha256: manifestDigest },
    subject,
    overall_status: pass === gates.length ? "pass" : "fail",
    counts: { total: gates.length, pass, fail: gates.length - pass },
    gates,
  };
}

function parseArgs(argv) {
  const options = {
    manifestPath: "config/company-os-maturity-gates.v1.json",
    evidenceDir: process.env.HSM_COMPANY_OS_MATURITY_EVIDENCE_DIR ?? null,
    releaseManifest: null,
    subject: process.env.HSM_COMPANY_OS_MATURITY_SUBJECT ?? null,
    write: null,
    strict: false,
    now: null,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--manifest") options.manifestPath = argv[++index] ?? fail("--manifest requires a path");
    else if (arg === "--evidence-dir") options.evidenceDir = argv[++index] ?? fail("--evidence-dir requires a path");
    else if (arg === "--release-manifest") options.releaseManifest = argv[++index] ?? fail("--release-manifest requires a path");
    else if (arg === "--subject") options.subject = argv[++index] ?? fail("--subject requires a value");
    else if (arg === "--write") options.write = argv[++index] ?? fail("--write requires a path");
    else if (arg === "--now") options.now = argv[++index] ?? fail("--now requires a date-time");
    else if (arg === "--strict") options.strict = true;
    else if (arg === "--help") {
      process.stdout.write("Usage: node scripts/company-os-maturity-report.mjs [--evidence-dir DIR] [--release-manifest FILE | --subject SUBJECT] [--write FILE] [--now RFC3339] [--strict]\n");
      process.exit(0);
    } else fail(`unknown argument: ${arg}`);
  }
  if (options.releaseManifest && options.subject) fail("--release-manifest and --subject are mutually exclusive");
  return options;
}

function subjectFromReleaseManifest(path) {
  const release = readJson(resolve(path), "release manifest");
  const subject = release?.source?.tree_digest;
  if (!/^sha256:[0-9a-f]{64}$/.test(subject ?? "")) fail("release manifest source.tree_digest is missing or invalid");
  return subject;
}

export function main(argv = process.argv.slice(2)) {
  const options = parseArgs(argv);
  const subject = options.releaseManifest ? subjectFromReleaseManifest(options.releaseManifest) : options.subject;
  const report = buildMaturityReport({
    manifestPath: options.manifestPath,
    evidenceDir: options.evidenceDir,
    subject,
    now: options.now ?? new Date(),
  });
  const output = `${JSON.stringify(report, null, 2)}\n`;
  if (options.write) {
    const destination = resolve(options.write);
    mkdirSync(dirname(destination), { recursive: true });
    writeFileSync(destination, output, { mode: 0o644 });
  }
  process.stdout.write(output);
  if (options.strict && report.overall_status !== "pass") process.exitCode = 1;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    main();
  } catch (error) {
    console.error(`maturity report: ${error.message}`);
    process.exitCode = 1;
  }
}
