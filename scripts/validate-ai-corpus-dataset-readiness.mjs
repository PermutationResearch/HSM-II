#!/usr/bin/env node

import { readFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";

const SCHEMA = "hsm.ai_corpus_dataset_readiness.v1";
const STATUSES = new Set(["pass", "fail", "pending", "not_applicable"]);
const REQUIRED_GATES = new Set([
  "normalized_source_retention",
  "adapter_fidelity_review",
  "credential_redaction",
  "privacy_rights_review",
  "deduplication",
  "quality_outcome_labels",
  "preference_pair_provenance",
  "train_eval_contamination",
  "tool_trajectory_fidelity",
]);
const PRIVATE_PATH = /(?:^|[\s"'])(?:\/Users\/|\/home\/|\/private\/tmp\/|~\/|[A-Za-z]:\\Users\\)/;
const CREDENTIAL = /(?:sk-(?:proj|or|live|test)?-?[A-Za-z0-9_-]{20,}|gh[opusr]_[A-Za-z0-9]{20,}|AIza[0-9A-Za-z_-]{20,})/;

function requireObject(value, label) {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`${label} must be an object`);
  }
  return value;
}

export function validateDatasetReadiness(input) {
  const manifest = requireObject(input, "dataset readiness manifest");
  if (manifest.schema !== SCHEMA) throw new Error(`unsupported schema: ${manifest.schema}`);
  if (!Array.isArray(manifest.gates) || manifest.gates.length === 0) {
    throw new Error("gates must be a non-empty array");
  }
  const ids = new Set();
  const gates = manifest.gates.map((value, index) => {
    const gate = requireObject(value, `gate ${index}`);
    if (!/^[a-z0-9_]{3,80}$/.test(gate.id ?? "")) throw new Error(`gate ${index} has invalid id`);
    if (ids.has(gate.id)) throw new Error(`duplicate gate id: ${gate.id}`);
    ids.add(gate.id);
    if (typeof gate.required !== "boolean") throw new Error(`gate ${gate.id} required must be boolean`);
    if (!STATUSES.has(gate.status)) throw new Error(`gate ${gate.id} has invalid status`);
    if (typeof gate.evidence !== "string" || gate.evidence.trim() === "") {
      throw new Error(`gate ${gate.id} requires evidence`);
    }
    if (PRIVATE_PATH.test(gate.evidence)) throw new Error(`gate ${gate.id} evidence contains a private path`);
    if (CREDENTIAL.test(gate.evidence)) throw new Error(`gate ${gate.id} evidence contains a credential`);
    return gate;
  });
  for (const id of REQUIRED_GATES) {
    const gate = gates.find((candidate) => candidate.id === id);
    if (!gate || gate.required !== true) throw new Error(`missing required gate: ${id}`);
  }
  const allRequiredPass = gates.filter((gate) => gate.required).every((gate) => gate.status === "pass");
  if (manifest.ready !== allRequiredPass) {
    throw new Error(`ready must equal required-gate result ${allRequiredPass}`);
  }
  if (typeof manifest.exportPerformed !== "boolean" || typeof manifest.remoteUploadPerformed !== "boolean") {
    throw new Error("exportPerformed and remoteUploadPerformed must be boolean");
  }
  if (manifest.exportPerformed && !allRequiredPass) {
    throw new Error("export requires every required gate to pass");
  }
  const remoteGate = gates.find((gate) => gate.id === "remote_upload_authority");
  if (manifest.remoteUploadPerformed && (!allRequiredPass || remoteGate?.status !== "pass")) {
    throw new Error("remote upload requires readiness and explicit remote_upload_authority evidence");
  }
  const serialized = JSON.stringify(manifest);
  if (PRIVATE_PATH.test(serialized)) throw new Error("manifest contains a private path");
  if (CREDENTIAL.test(serialized)) throw new Error("manifest contains a credential");
  return manifest;
}

function main() {
  const path = process.argv[2] ?? fileURLToPath(new URL("../config/ai-corpus-dataset-readiness.v1.json", import.meta.url));
  const manifest = validateDatasetReadiness(JSON.parse(readFileSync(path, "utf8")));
  const required = manifest.gates.filter((gate) => gate.required);
  process.stdout.write(`${JSON.stringify({
    schema: manifest.schema,
    valid: true,
    ready: manifest.ready,
    exportPerformed: manifest.exportPerformed,
    remoteUploadPerformed: manifest.remoteUploadPerformed,
    requiredPassed: required.filter((gate) => gate.status === "pass").length,
    requiredTotal: required.length,
  })}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
