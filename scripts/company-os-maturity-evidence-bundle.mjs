#!/usr/bin/env node
// Collect immutable, release-bound review drafts. This never creates signatures
// or upgrades a test receipt into independent verification.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, relative, resolve, sep } from "node:path";
import { EVIDENCE_SCHEMA, GATES_SCHEMA } from "./company-os-maturity-report.mjs";

const sha = (bytes) => `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
const read = (path) => JSON.parse(readFileSync(path, "utf8"));
const requireValue = (condition, message) => { if (!condition) throw new Error(message); };
const inside = (base, path) => {
  const part = relative(base, path);
  return part !== ".." && !part.startsWith(`..${sep}`) && !isAbsolute(part);
};

export function bundleEvidence({ manifestPath, receiptsPath, outputDir, now = new Date() }) {
  const manifestBytes = readFileSync(manifestPath);
  const manifest = JSON.parse(manifestBytes);
  const input = read(receiptsPath);
  const inputRoot = realpathSync(dirname(resolve(receiptsPath)));
  const generatedAt = new Date(now);
  requireValue(Number.isFinite(generatedAt.getTime()), "invalid collection time");
  requireValue(manifest.schema === GATES_SCHEMA && Array.isArray(manifest.gates), "invalid gate manifest");
  requireValue(input.schema === "hsm.company_os.maturity_receipts.v1", "invalid receipt bundle schema");
  requireValue(/^sha256:[0-9a-f]{64}$/.test(input.subject ?? ""), "exact release subject is required");
  for (const key of ["source_revision", "run_uri", "command", "environment"]) {
    requireValue(typeof input.provenance?.[key] === "string" && input.provenance[key].trim(), `provenance.${key} is required`);
  }
  requireValue(Array.isArray(input.checks), "checks must be an array");
  requireValue(!existsSync(outputDir), "output directory already exists; refuse to replace review evidence");
  const allowed = new Map(manifest.gates.map((gate) => [gate.id, new Set(gate.requirements.map(({ id }) => id))]));
  const seen = new Set();
  const artifacts = new Map();
  const checked = new Map();
  for (const receipt of input.checks) {
    const identity = `${receipt.gate_id}/${receipt.id}`;
    requireValue(allowed.get(receipt.gate_id)?.has(receipt.id), `unknown requirement ${identity}`);
    requireValue(!seen.has(identity), `duplicate requirement ${identity}`);
    seen.add(identity);
    requireValue(["pass", "fail", "unknown"].includes(receipt.status), `invalid status ${identity}`);
    requireValue(receipt.subject === input.subject && receipt.source_revision === input.provenance.source_revision, `wrong release binding ${identity}`);
    const completed = Date.parse(receipt.completed_at);
    const gate = manifest.gates.find(({ id }) => id === receipt.gate_id);
    requireValue(Number.isFinite(completed) && completed <= generatedAt.getTime(), `invalid or future completion ${identity}`);
    requireValue(generatedAt.getTime() - completed < gate.freshness_hours * 3600000, `stale receipt ${identity}`);
    requireValue(typeof receipt.summary === "string" && receipt.summary.trim(), `summary required ${identity}`);
    requireValue(["automated", "offline_fixture", "provider_sandbox", "live", "clean_machine"].includes(receipt.evidence_kind), `invalid evidence kind ${identity}`);
    requireValue(Array.isArray(receipt.artifacts) && receipt.artifacts.length > 0, `proof artifacts required ${identity}`);
    const copies = receipt.artifacts.map((artifact) => {
      requireValue(typeof artifact.path === "string" && !isAbsolute(artifact.path), `artifact must be relative ${identity}`);
      const lexical = resolve(inputRoot, artifact.path);
      requireValue(inside(inputRoot, lexical), `artifact escapes receipt directory ${identity}`);
      const path = realpathSync(lexical);
      requireValue(inside(inputRoot, path) && statSync(path).isFile(), `artifact escapes receipt directory or is not a file ${identity}`);
      const bytes = readFileSync(path);
      const digest = sha(bytes);
      requireValue(artifact.sha256 === digest, `artifact digest mismatch ${identity}`);
      const copyPath = `artifacts/${digest.slice(7)}.proof`;
      artifacts.set(copyPath, bytes);
      return { path: copyPath, sha256: digest };
    });
    requireValue(!(identity === "connector_lifecycle/provider_canary" && receipt.status === "pass"
      && !["provider_sandbox", "live"].includes(receipt.evidence_kind)), "offline fixtures cannot pass provider canaries");
    checked.set(identity, { id: receipt.id, status: receipt.status, summary: receipt.summary, evidence_kind: receipt.evidence_kind, artifacts: copies });
  }
  const drafts = manifest.gates.map((gate) => {
    const checks = gate.requirements.map(({ id }) => checked.get(`${gate.id}/${id}`) ?? {
      id, status: "unknown", summary: "No release-bound verification receipt supplied.", artifacts: [],
    });
    const completionTimes = input.checks.filter((item) => item.gate_id === gate.id).map((item) => Date.parse(item.completed_at));
    // Collection cannot renew the age of proof. Unrun gates remain unknown.
    const evidenceTime = completionTimes.length ? Math.min(...completionTimes) : generatedAt.getTime();
    return {
      schema: EVIDENCE_SCHEMA, gate_id: gate.id, manifest_digest: sha(manifestBytes), subject: input.subject,
      generated_at: new Date(evidenceTime).toISOString(),
      expires_at: new Date(evidenceTime + gate.freshness_hours * 3600000).toISOString(),
      status: checks.some(({ status }) => status === "fail") ? "fail" : checks.every(({ status }) => status === "pass") ? "pass" : "unknown",
      checks, provenance: input.provenance, attestations: [],
    };
  });
  // All inputs are validated before any output is created.
  mkdirSync(resolve(outputDir, "artifacts"), { recursive: true });
  for (const [path, bytes] of artifacts) writeFileSync(resolve(outputDir, path), bytes, { flag: "wx" });
  for (const draft of drafts) writeFileSync(resolve(outputDir, `${draft.gate_id}.json`), `${JSON.stringify(draft, null, 2)}\n`, { flag: "wx" });
  const summary = { schema: "hsm.company_os.maturity_review_bundle.v1", subject: input.subject, generated_at: generatedAt.toISOString(), signed: false, counts: { supplied: seen.size, pending: drafts.flatMap(({ checks }) => checks).filter(({ status }) => status === "unknown").length }, review_required: "Producer and independent verifier signatures are required before strict gates can pass." };
  writeFileSync(resolve(outputDir, "review-bundle.json"), `${JSON.stringify(summary, null, 2)}\n`, { flag: "wx" });
  return summary;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    const args = process.argv.slice(2);
    const options = {};
    for (let i = 0; i < args.length; i += 2) {
      const key = { "--manifest": "manifestPath", "--receipts": "receiptsPath", "--output": "outputDir" }[args[i]];
      requireValue(key && args[i + 1], "Usage: node scripts/company-os-maturity-evidence-bundle.mjs --manifest FILE --receipts FILE --output NEW_DIR");
      options[key] = resolve(args[i + 1]);
    }
    requireValue(options.manifestPath && options.receiptsPath && options.outputDir, "manifest, receipts and output are required");
    process.stdout.write(`${JSON.stringify(bundleEvidence(options), null, 2)}\n`);
  } catch (error) { console.error(`maturity evidence bundle: ${error.message}`); process.exitCode = 1; }
}
