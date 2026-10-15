import test from "node:test";
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { attestationPayload } from "./company-os-maturity-attestation.mjs";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import {
  buildMaturityReport as buildReport,
  EVIDENCE_SCHEMA,
  EXPECTED_GATE_IDS,
  GATES_SCHEMA,
  REPORT_SCHEMA,
} from "./company-os-maturity-report.mjs";

const ROOT = resolve(new URL("..", import.meta.url).pathname);
const MANIFEST_PATH = resolve(ROOT, "config/company-os-maturity-gates.v1.json");
const SUBJECT = `sha256:${"a".repeat(64)}`;
const NOW = new Date("2026-09-06T13:00:00.000Z");
const SIGNING_KEYS = ["producer", "verifier"].map((role) => ({ role, ...generateKeyPairSync("ed25519") }));
const TRUSTED_SIGNERS = SIGNING_KEYS.map(({ role, publicKey }) => ({
  key_id: role, role, principal: `fixture-${role}`, gate_ids: EXPECTED_GATE_IDS,
  public_key: publicKey.export({ type: "spki", format: "pem" }),
}));

function buildMaturityReport(options) {
  const fixtureRoot = existsSync(join(options.evidenceDir, "config/company-os-maturity-gates.v1.json")) ? options.evidenceDir : options.rootDir;
  return buildReport({ trustedSigners: TRUSTED_SIGNERS, ...options, rootDir: fixtureRoot });
}

function attest(evidence) {
  evidence.provenance ??= { source_revision: "fixture-commit", run_uri: "https://ci.example.test/runs/123", command: "node --test", environment: "isolated-ci" };
  evidence.attestations = SIGNING_KEYS.map(({ role }) => ({ role, key_id: role }));
  const payload = attestationPayload(evidence);
  evidence.attestations.forEach((item, index) => { item.signature = sign(null, payload, SIGNING_KEYS[index].privateKey).toString("base64"); });
  return evidence;
}

function sha256(bytes) {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

function readJson(path) {
  return JSON.parse(readFileSync(path, "utf8"));
}

function withEvidenceDir(callback) {
  const directory = mkdtempSync(join(tmpdir(), "company-os-maturity-"));
  try {
    return callback(directory);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

function writePassingEvidence(directory) {
  const manifest = readJson(MANIFEST_PATH);
  for (const gate of manifest.gates) gate.source_paths = gate.source_paths.map((path) => resolve(ROOT, path));
  manifest.release_baseline.capability_path = "capabilities.json";
  const capabilities = readJson(resolve(ROOT, "docs/company-os/supported-capabilities.json"));
  capabilities.releaseGate = "ready";
  for (const item of capabilities.capabilities) {
    if (item.status === "must-prove") { item.status = "release-supported"; item.evidence = ["fixture-receipt"]; if (!item.shellSurface) item.shellSurface = "fixture-surface"; }
  }
  writeFileSync(join(directory, "capabilities.json"), JSON.stringify(capabilities));
  mkdirSync(join(directory, "config"), { recursive: true });
  const manifestBytes = JSON.stringify(manifest);
  writeFileSync(join(directory, "config/company-os-maturity-gates.v1.json"), manifestBytes);
  const manifestDigest = sha256(manifestBytes);
  for (const gate of manifest.gates) {
    const proofName = `${gate.id}.proof.json`;
    const proof = `${JSON.stringify({ gate_id: gate.id, result: "pass" })}\n`;
    writeFileSync(join(directory, proofName), proof);
    writeFileSync(join(directory, `${gate.id}.json`), `${JSON.stringify(attest({
      schema: EVIDENCE_SCHEMA,
      gate_id: gate.id,
      manifest_digest: manifestDigest,
      subject: SUBJECT,
      generated_at: "2026-09-06T12:00:00.000Z",
      expires_at: "2026-09-07T12:00:00.000Z",
      status: "pass",
      checks: gate.requirements.map((requirement) => ({
        id: requirement.id,
        status: "pass",
        ...(requirement.id === "provider_canary" ? { evidence_kind: "provider_sandbox" } : {}),
        summary: "contract fixture",
        artifacts: [{ path: proofName, sha256: sha256(proof) }],
      })),
    }), null, 2)}\n`);
  }
}

test("canonical manifest names exactly nine evidence-backed maturity gates", () => {
  const manifest = readJson(MANIFEST_PATH);
  assert.equal(manifest.schema, GATES_SCHEMA);
  assert.deepEqual(manifest.gates.map((gate) => gate.id), EXPECTED_GATE_IDS);
  for (const gate of manifest.gates) {
    assert.ok(gate.truth);
    assert.ok(gate.success_claim);
    assert.ok(gate.owner);
    assert.ok(gate.freshness_hours > 0);
    assert.ok(gate.requirements.length >= 4);
    assert.equal(new Set(gate.requirements.map((requirement) => requirement.id)).size, gate.requirements.length);
    for (const sourcePath of gate.source_paths) assert.ok(existsSync(resolve(ROOT, sourcePath)), `${gate.id} source exists: ${sourcePath}`);
  }
});

test("missing evidence produces nine explicit failures, never skips", () => withEvidenceDir((evidenceDir) => {
  const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW });
  assert.equal(report.schema, REPORT_SCHEMA);
  assert.equal(report.overall_status, "fail");
  assert.deepEqual(report.counts, { total: 9, pass: 0, fail: 9 });
  for (const gate of report.gates) {
    assert.equal(gate.status, "fail");
    assert.match(gate.reasons.join(" "), /missing evidence/);
    assert.ok(gate.requirements.every((requirement) => requirement.status === "missing"));
  }
}));

for (const kind of [undefined, "offline_fixture"]) {
test(`${kind ?? "unclassified"} connector evidence cannot satisfy the provider canary even with valid signatures`, () => withEvidenceDir((evidenceDir) => {
  writePassingEvidence(evidenceDir);
  const path = join(evidenceDir, "connector_lifecycle.json");
  const evidence = readJson(path);
  evidence.checks.find((check) => check.id === "provider_canary").evidence_kind = kind;
  writeFileSync(path, JSON.stringify(attest(evidence)));
  const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW });
  const gate = report.gates.find((gate) => gate.id === "connector_lifecycle");
  assert.equal(gate.status, "fail");
  assert.match(gate.reasons.join(" "), /credentialed provider/);
}));
}

for (const mutation of ["preview", "missing"]) {
  test(`release cannot pass when a baseline capability is ${mutation}`, () => withEvidenceDir((evidenceDir) => {
    writePassingEvidence(evidenceDir);
    const path = join(evidenceDir, "capabilities.json");
    const capabilities = readJson(path);
    if (mutation === "preview") capabilities.capabilities.find((item) => item.id === "proof-task").status = "preview";
    else capabilities.capabilities = capabilities.capabilities.filter((item) => item.id !== "proof-task");
    writeFileSync(path, JSON.stringify(capabilities));
    const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW });
    assert.equal(report.gates.find((gate) => gate.id === "approval_projection_coverage").status, "fail");
    assert.match(report.gates[0].reasons.join(" "), /baseline.*proof-task/);
  }));
}

test("locally declared passes without producer and verifier signatures cannot establish maturity", () => withEvidenceDir((evidenceDir) => {
  writePassingEvidence(evidenceDir);
  for (const id of EXPECTED_GATE_IDS) {
    const path = join(evidenceDir, `${id}.json`);
    const evidence = readJson(path);
    delete evidence.attestations;
    writeFileSync(path, JSON.stringify(evidence));
  }
  const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW });
  assert.equal(report.overall_status, "fail", "hashes alone cannot attest who ran and verified the checks");
  assert.ok(report.gates.every((gate) => gate.reasons.some((reason) => /attestation/.test(reason))));
}));

test("signed evidence is rejected without an independently configured trust registry", () => withEvidenceDir((evidenceDir) => {
  writePassingEvidence(evidenceDir);
  const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW, trustedSigners: [] });
  assert.equal(report.counts.fail, 9);
  assert.match(report.gates[0].reasons.join(" "), /untrusted/);
}));

test("changing a signed claim invalidates its attestations even when its artifacts still match", () => withEvidenceDir((evidenceDir) => {
  writePassingEvidence(evidenceDir);
  const path = join(evidenceDir, "memory_retrieval_quality.json");
  const evidence = readJson(path);
  evidence.checks[0].summary = "different reviewed claim";
  writeFileSync(path, JSON.stringify(evidence));
  const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW });
  assert.equal(report.counts.fail, 1);
  assert.match(report.gates.find((gate) => gate.id === evidence.gate_id).reasons.join(" "), /signature is invalid/);
}));

for (const mutation of ["same-principal", "revoked", "wrong-scope", "same-key"]) {
  test(`attestation rejects ${mutation} signers`, () => withEvidenceDir((evidenceDir) => {
    writePassingEvidence(evidenceDir);
    const trustedSigners = structuredClone(TRUSTED_SIGNERS);
    if (mutation === "same-principal") trustedSigners[1].principal = trustedSigners[0].principal;
    if (mutation === "revoked") trustedSigners[1].revoked = true;
    if (mutation === "wrong-scope") trustedSigners[1].gate_ids = [];
    if (mutation === "same-key") {
      trustedSigners[1].public_key = trustedSigners[0].public_key;
      for (const id of EXPECTED_GATE_IDS) {
        const path = join(evidenceDir, `${id}.json`);
        const evidence = readJson(path);
        evidence.attestations[1].signature = sign(null, attestationPayload(evidence), SIGNING_KEYS[0].privateKey).toString("base64");
        writeFileSync(path, JSON.stringify(evidence));
      }
    }
    const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW, trustedSigners });
    assert.equal(report.counts.fail, 9);
    assert.ok(report.gates.every((gate) => gate.reasons.some((reason) => /attestation/.test(reason))));
  }));
}

test("signed evidence without run provenance remains a failure", () => withEvidenceDir((evidenceDir) => {
  writePassingEvidence(evidenceDir);
  const path = join(evidenceDir, "memory_capture_coverage.json");
  const evidence = readJson(path);
  delete evidence.provenance.command;
  writeFileSync(path, JSON.stringify(attest(evidence)));
  const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW });
  assert.equal(report.counts.fail, 1);
  assert.match(report.gates.find((gate) => gate.id === evidence.gate_id).reasons.join(" "), /provenance.command is required/);
}));

test("all gates pass only with complete, fresh, subject-bound, digest-verified evidence", () => withEvidenceDir((evidenceDir) => {
  writePassingEvidence(evidenceDir);
  const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW });
  assert.equal(report.overall_status, "pass");
  assert.deepEqual(report.counts, { total: 9, pass: 9, fail: 0 });
  assert.ok(report.gates.every((gate) => gate.status === "pass" && gate.reasons.length === 0));
}));

test("stale, mismatched, incomplete, tampered, and escaping evidence fails closed", () => withEvidenceDir((evidenceDir) => {
  writePassingEvidence(evidenceDir);
  const evidencePath = join(evidenceDir, "memory_retrieval_quality.json");
  const evidence = readJson(evidencePath);
  evidence.subject = `sha256:${"b".repeat(64)}`;
  evidence.generated_at = "2026-08-01T00:00:00.000Z";
  evidence.checks.pop();
  evidence.checks[0].artifacts[0].path = "../outside-proof.json";
  writeFileSync(evidencePath, `${JSON.stringify(evidence, null, 2)}\n`);

  const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW });
  const gate = report.gates.find((candidate) => candidate.id === "memory_retrieval_quality");
  assert.equal(report.overall_status, "fail");
  assert.equal(gate.status, "fail");
  assert.match(gate.reasons.join("\n"), /does not match/);
  assert.match(gate.reasons.join("\n"), /freshness limit/);
  assert.match(gate.reasons.join("\n"), /required check is missing/);
  assert.match(gate.reasons.join("\n"), /escapes the evidence directory/);
}));

test("malformed or schema-divergent evidence remains a reportable gate failure", () => withEvidenceDir((evidenceDir) => {
  writePassingEvidence(evidenceDir);
  writeFileSync(join(evidenceDir, "connector_lifecycle.json"), "{not-json\n");
  const qualityPath = join(evidenceDir, "integrity_quality_separation.json");
  const quality = readJson(qualityPath);
  quality.unreviewed_override = true;
  quality.checks[0].unexpected = true;
  writeFileSync(qualityPath, `${JSON.stringify(quality, null, 2)}\n`);

  const report = buildMaturityReport({ rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW });
  const connector = report.gates.find((gate) => gate.id === "connector_lifecycle");
  const qualityGate = report.gates.find((gate) => gate.id === "integrity_quality_separation");
  assert.equal(report.counts.fail, 2);
  assert.match(connector.reasons.join("\n"), /invalid evidence JSON/);
  assert.match(qualityGate.reasons.join("\n"), /unknown fields: unreviewed_override/);
  assert.match(qualityGate.reasons.join("\n"), /unknown fields: unexpected/);
}));

test("strict CLI exits nonzero and emits a machine-readable report when proof is absent", () => withEvidenceDir((evidenceDir) => {
  const result = spawnSync(process.execPath, [
    resolve(ROOT, "scripts/company-os-maturity-report.mjs"),
    "--evidence-dir", evidenceDir,
    "--subject", SUBJECT,
    "--now", NOW.toISOString(),
    "--strict",
  ], { cwd: ROOT, encoding: "utf8" });
  assert.equal(result.status, 1, result.stderr);
  const report = JSON.parse(result.stdout);
  assert.equal(report.overall_status, "fail");
  assert.deepEqual(report.counts, { total: 9, pass: 0, fail: 9 });
}));

test("published evidence and report schemas describe the runtime contract", () => {
  const evidenceSchema = readJson(resolve(ROOT, "schemas/company_os_maturity_evidence.v1.json"));
  const reportSchema = readJson(resolve(ROOT, "schemas/company_os_maturity_report.v1.json"));
  assert.equal(evidenceSchema.properties.schema.const, EVIDENCE_SCHEMA);
  assert.equal(reportSchema.properties.schema.const, REPORT_SCHEMA);
  assert.equal(reportSchema.properties.counts.properties.total.const, 9);
  assert.equal(reportSchema.properties.gates.minItems, 9);
  assert.equal(reportSchema.properties.gates.maxItems, 9);
});

test("market readiness fails closed through the nine-gap maturity verifier", () => {
  const readiness = readFileSync(resolve(ROOT, "scripts/company-os-market-readiness.sh"), "utf8");
  assert.match(readiness, /Nine-gap maturity evidence/);
  assert.match(readiness, /company-os-maturity-report\.mjs/);
  assert.match(readiness, /--release-manifest "\$REPORT_DIR\/release-manifest\.json"/);
  assert.match(readiness, /--write "\$REPORT_DIR\/maturity-report\.json"/);
  assert.match(readiness, /--strict/);
});


test("signed matching proof cannot escape through a symlink", () => withEvidenceDir((evidenceDir) => withEvidenceDir((outside) => {
  writePassingEvidence(evidenceDir);
  const evidencePath = join(evidenceDir, "integrity_quality_separation.json");
  const evidence = readJson(evidencePath);
  const proof = "external proof with valid digest";
  writeFileSync(join(outside, "proof.log"), proof);
  symlinkSync(join(outside, "proof.log"), join(evidenceDir, "linked.log"));
  evidence.checks[0].artifacts = [{path: "linked.log", sha256: sha256(proof)}];
  writeFileSync(evidencePath, JSON.stringify(attest(evidence)));
  const report = buildMaturityReport({rootDir: ROOT, evidenceDir, subject: SUBJECT, now: NOW});
  const gate = report.gates.find(({id}) => id === "integrity_quality_separation");
  assert.equal(gate.status, "fail");
  assert.match(gate.reasons.join(" "), /escapes the evidence directory/);
})));
