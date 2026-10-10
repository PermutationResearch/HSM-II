import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { bundleEvidence } from "./company-os-maturity-evidence-bundle.mjs";
import { buildMaturityReport } from "./company-os-maturity-report.mjs";

const root = resolve(new URL("..", import.meta.url).pathname);
const manifestPath = join(root, "config/company-os-maturity-gates.v1.json");
const now = new Date("2026-10-10T18:00:00Z");
const subject = `sha256:${"a".repeat(64)}`;
const hash = (bytes) => `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
function fixture(run) {
  const dir = mkdtempSync(join(tmpdir(), "maturity-bundle-"));
  const outside = mkdtempSync(join(tmpdir(), "maturity-outside-"));
  const proof = "actual check output for isolated fixture\n";
  writeFileSync(join(dir, "proof.log"), proof);
  const input = {
    schema: "hsm.company_os.maturity_receipts.v1", subject,
    provenance: { source_revision: "fixture-commit", run_uri: "fixture:test", command: "node --test", environment: "offline-test" },
    checks: [{ gate_id: "connector_lifecycle", id: "support_classification", status: "pass", summary: "Catalog exposes classification", subject, source_revision: "fixture-commit", completed_at: now.toISOString(), evidence_kind: "automated", artifacts: [{ path: "proof.log", sha256: hash(proof) }] }],
  };
  const receiptsPath = join(dir, "receipts.json");
  const outputDir = join(dir, "bundle");
  const collect = () => { writeFileSync(receiptsPath, JSON.stringify(input)); return bundleEvidence({ manifestPath, receiptsPath, outputDir, now }); };
  try { run({ dir, outside, input, outputDir, collect }); }
  finally { rmSync(dir, { recursive: true, force: true }); rmSync(outside, { recursive: true, force: true }); }
}

test("collected passing check remains independently unverified and omitted checks remain unknown", () => fixture(({ dir, outputDir, collect }) => {
  const summary = collect();
  assert.equal(summary.signed, false);
  const gate = JSON.parse(readFileSync(join(outputDir, "connector_lifecycle.json")));
  assert.equal(gate.status, "unknown");
  assert.equal(gate.checks[0].status, "pass");
  assert.ok(gate.checks.slice(1).every(({ status }) => status === "unknown"));
  writeFileSync(join(dir, "proof.log"), "changed after collection");
  const copied = readFileSync(join(outputDir, gate.checks[0].artifacts[0].path));
  assert.equal(hash(copied), gate.checks[0].artifacts[0].sha256);
  const report = buildMaturityReport({ rootDir: root, evidenceDir: outputDir, subject, now });
  assert.equal(report.counts.pass, 0);
  assert.ok(report.gates.every(({ reasons }) => reasons.some((reason) => reason.includes("independent verifier"))));
  assert.throws(collect, /already exists/);
}));

for (const [label, mutate, pattern] of [
  ["different candidate", (input) => { input.checks[0].subject = "other"; }, /wrong release binding/],
  ["stale result", (input) => { input.checks[0].completed_at = "2020-01-01T00:00:00Z"; }, /stale receipt/],
  ["modified proof", (input) => { input.checks[0].artifacts[0].sha256 = hash("tampered"); }, /digest mismatch/],
  ["unknown check", (input) => { input.checks[0].id = "invented"; }, /unknown requirement/],
  ["duplicate check", (input) => { input.checks.push(input.checks[0]); }, /duplicate requirement/],
  ["fixture provider canary", (input) => { input.checks[0].id = "provider_canary"; input.checks[0].evidence_kind = "offline_fixture"; }, /offline fixtures/],
]) {
  test(`rejects ${label} before writing evidence`, () => fixture(({ input, outputDir, collect }) => {
    mutate(input);
    assert.throws(collect, pattern);
    assert.equal(existsSync(outputDir), false);
  }));
}

test("rejects symlink escape even with matching proof digest", () => fixture(({ dir, outside, input, outputDir, collect }) => {
  writeFileSync(join(outside, "private.log"), "outside proof");
  symlinkSync(join(outside, "private.log"), join(dir, "linked.log"));
  input.checks[0].artifacts = [{ path: "linked.log", sha256: hash("outside proof") }];
  assert.throws(collect, /escapes receipt directory/);
  assert.equal(existsSync(outputDir), false);
}));

test("collection preserves original proof age rather than refreshing expiration", () => fixture(({ input, outputDir, collect }) => {
  input.checks[0].completed_at = "2026-10-09T18:00:00Z";
  collect();
  const gate = JSON.parse(readFileSync(join(outputDir, "connector_lifecycle.json")));
  assert.equal(gate.generated_at, "2026-10-09T18:00:00.000Z");
  assert.equal(Date.parse(gate.expires_at) - Date.parse(gate.generated_at), 720 * 3600000);
}));
