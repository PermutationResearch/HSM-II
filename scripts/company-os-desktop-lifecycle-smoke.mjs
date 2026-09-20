#!/usr/bin/env node

import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, resolve } from "node:path";
import { spawnSync } from "node:child_process";

export const PHASES = [
  "clean_install",
  "launch",
  "guided_first_run",
  "proof_receipt",
  "restart",
  "provider_failure",
  "provider_recovery",
  "upgrade",
  "rollback",
  "uninstall",
  "purge_uninstall",
];

const SCHEMA = "hsm.company_os.desktop_lifecycle_evidence.v1";

function parseArgs(argv) {
  const options = {};
  for (let index = 0; index < argv.length; index += 1) {
    const value = argv[index];
    if (value === "--candidate" || value === "--hooks-dir" || value === "--evidence" || value === "--candidate-id") {
      const next = argv[++index];
      if (!next) throw new Error(`${value} requires a value`);
      options[value.slice(2).replaceAll("-", "_")] = next;
    } else {
      throw new Error(`unknown argument: ${value}`);
    }
  }
  for (const required of ["candidate", "hooks_dir", "evidence"]) {
    if (!options[required]) throw new Error(`--${required.replaceAll("_", "-")} is required`);
  }
  return options;
}

function sha256(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

function redact(text) {
  return text
    .replace(/\b(?:sk|pk|ghp|github_pat|Bearer)[-_A-Za-z0-9]{12,}\b/gi, "[redacted]")
    .replace(/([?&](?:token|key|secret|code)=)[^\s&]+/gi, "$1[redacted]")
    .slice(-8_000);
}

function lastJsonObject(text) {
  const lines = text.split(/\r?\n/).map((line) => line.trim()).filter(Boolean).reverse();
  for (const line of lines) {
    try {
      const value = JSON.parse(line);
      if (value && typeof value === "object" && !Array.isArray(value)) return value;
    } catch {
      // Hooks may emit human progress before their final JSON evidence line.
    }
  }
  return {};
}

function validatePhaseEvidence(name, evidence) {
  if (evidence.skipped === true) throw new Error(`${name} reported skipped`);
  if (name === "proof_receipt" && !String(evidence.receiptId ?? "").trim()) {
    throw new Error("proof_receipt did not return receiptId");
  }
  if (name === "provider_failure" && evidence.failureObserved !== true) {
    throw new Error("provider_failure did not prove an injected provider failure");
  }
  if (name === "provider_recovery" && !String(evidence.receiptId ?? "").trim()) {
    throw new Error("provider_recovery did not return a successful receiptId");
  }
  if ((name === "upgrade" || name === "rollback") && !String(evidence.version ?? "").trim()) {
    throw new Error(`${name} did not return the observed version`);
  }
}

function runPhase({ phase, hook, candidate, digest, candidateId }) {
  const mode = statSync(hook).mode;
  if ((mode & 0o111) === 0) throw new Error(`${phase} hook is not executable: ${hook}`);
  const startedAt = new Date().toISOString();
  const result = spawnSync(hook, [candidate], {
    encoding: "utf8",
    env: {
      ...process.env,
      HSM_DESKTOP_CANDIDATE_PATH: candidate,
      HSM_DESKTOP_CANDIDATE_SHA256: digest,
      HSM_DESKTOP_CANDIDATE_ID: candidateId,
      HSM_DESKTOP_LIFECYCLE_PHASE: phase,
    },
    maxBuffer: 2 * 1024 * 1024,
  });
  const stdout = redact(result.stdout ?? "");
  const stderr = redact(result.stderr ?? "");
  if (result.error) throw new Error(`${phase} could not run: ${result.error.message}`);
  if (result.status !== 0) {
    throw new Error(`${phase} failed with exit ${result.status}: ${stderr || stdout || "no output"}`);
  }
  const details = lastJsonObject(stdout);
  validatePhaseEvidence(phase, details);
  return {
    name: phase,
    status: "passed",
    startedAt,
    finishedAt: new Date().toISOString(),
    details,
    output: stdout,
  };
}

export function runLifecycle(options) {
  const candidate = resolve(options.candidate);
  const hooksDir = resolve(options.hooks_dir);
  const evidencePath = resolve(options.evidence);
  if (!existsSync(candidate) || !statSync(candidate).isFile()) {
    throw new Error(`candidate is not a file: ${candidate}`);
  }
  if (!existsSync(hooksDir) || !statSync(hooksDir).isDirectory()) {
    throw new Error(`hooks directory is missing: ${hooksDir}`);
  }
  const digest = sha256(candidate);
  const candidateId = options.candidate_id ?? `${basename(candidate)}-${digest.slice(0, 12)}`;
  const record = {
    schema: SCHEMA,
    candidateId,
    candidate: { file: basename(candidate), sha256: digest, bytes: statSync(candidate).size },
    startedAt: new Date().toISOString(),
    status: "running",
    phases: [],
  };
  mkdirSync(dirname(evidencePath), { recursive: true });
  const persist = () => writeFileSync(evidencePath, `${JSON.stringify(record, null, 2)}\n`, { mode: 0o600 });
  persist();
  try {
    for (const phase of PHASES) {
      if (sha256(candidate) !== digest) throw new Error(`candidate digest changed before ${phase}`);
      const hook = resolve(hooksDir, phase);
      if (!existsSync(hook) || !statSync(hook).isFile()) {
        throw new Error(`required lifecycle hook is missing: ${phase}`);
      }
      record.phases.push(runPhase({ phase, hook, candidate, digest, candidateId }));
      persist();
    }
    if (sha256(candidate) !== digest) throw new Error("candidate digest changed during lifecycle");
    record.status = "passed";
    record.finishedAt = new Date().toISOString();
    persist();
    return record;
  } catch (error) {
    record.status = "failed";
    record.finishedAt = new Date().toISOString();
    record.error = redact(error instanceof Error ? error.message : String(error));
    persist();
    throw error;
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    const record = runLifecycle(parseArgs(process.argv.slice(2)));
    process.stdout.write(`${JSON.stringify({ candidateId: record.candidateId, status: record.status })}\n`);
  } catch (error) {
    process.stderr.write(`company-os-desktop lifecycle failed: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  }
}
