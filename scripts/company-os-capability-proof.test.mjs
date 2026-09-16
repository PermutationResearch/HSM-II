import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { buildCapabilityProofReport } from "./company-os-capability-proof.mjs";

const ROOT = resolve(new URL("..", import.meta.url).pathname);
const AUDIENCE_IDS = ["company", "user", "ai_builder", "manager"];

test("the proof report maps every canonical capability to all four audiences", () => {
  const report = buildCapabilityProofReport({
    rootDir: ROOT,
    now: new Date("2026-09-12T12:00:00.000Z"),
  });

  assert.equal(report.schema, "hsm.company_os.capability_proof_report.v1");
  assert.deepEqual(report.audiences.map((audience) => audience.id), AUDIENCE_IDS);
  assert.equal(report.capabilities.length, 17);
  assert.deepEqual(
    report.capabilities.map((capability) => capability.id),
    [
      "runtime-bootstrap",
      "company-create-connect",
      "principal-activation",
      "model-configuration-adoption",
      "proof-task",
      "task-workspace",
      "agent-run-stream",
      "approvals",
      "evidence-receipts",
      "trace-observability",
      "memory",
      "recovery",
      "update-uninstall",
      "organization-modeling",
      "repository-worktrees",
      "terminal",
      "harness-debugging",
    ],
  );
  for (const capability of report.capabilities) {
    assert.deepEqual(Object.keys(capability.audience_scenarios), AUDIENCE_IDS);
    assert.ok(Object.values(capability.audience_scenarios).every(Boolean));
  }
});

test("future claims remain proposed and carry cross-vertical proof experiments", () => {
  const report = buildCapabilityProofReport({
    rootDir: ROOT,
    now: new Date("2026-09-12T12:00:00.000Z"),
  });

  assert.equal(report.proposed_capabilities.length, 10);
  assert.equal(report.counts.audience_scenarios, 108);
  assert.deepEqual(
    report.proposed_capabilities.map((capability) => capability.id),
    [
      "policy-conflict-detection",
      "policy-impact-analysis",
      "procedure-expiration-review",
      "postmortem-handbook-recommendations",
      "incident-command-orchestration",
      "vendor-sla-scoring",
      "customer-appeals-receipts",
      "cross-department-roi",
      "handbook-merger",
      "natural-language-policy-compiler",
    ],
  );
  for (const capability of report.proposed_capabilities) {
    assert.equal(capability.status, "proposed");
    assert.deepEqual(Object.keys(capability.audienceScenarios), AUDIENCE_IDS);
    assert.ok(capability.verticalExamples.length >= 3);
    assert.ok(capability.proofRequired.length >= 2);
  }
});

test("policy conflict detection exposes synthetic proof artifacts without becoming a product claim", () => {
  const report = buildCapabilityProofReport({
    rootDir: ROOT,
    now: new Date("2026-09-13T12:00:00.000Z"),
  });
  const capability = report.proposed_capabilities.find((item) => item.id === "policy-conflict-detection");

  assert.equal(capability.status, "proposed");
  assert.deepEqual(capability.proofArtifacts.map((artifact) => artifact.path), [
    "scripts/company-os-policy-conflict-proof.mjs",
    "fixtures/company-os-policy-conflict-proof/manifest.v1.json",
    "docs/company-os/POLICY_CONFLICT_PROOF.md",
  ]);
  assert.ok(capability.proofArtifacts.every((artifact) => artifact.claim === "synthetic_only"));
});

test("the confirmed CLI prints a buyer-readable proof ledger without overclaiming tests", () => {
  const result = spawnSync(
    process.execPath,
    ["scripts/company-os-capability-proof.mjs", "--now", "2026-09-12T12:00:00.000Z"],
    { cwd: ROOT, encoding: "utf8" },
  );

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /^# Company OS Capability Proof Ledger/m);
  assert.match(result.stdout, /108 audience-specific scenarios/);
  assert.match(result.stdout, /Declared paths and test contracts are not executed or passing evidence/);
  assert.match(result.stdout, /## Proposed Capabilities/);
  assert.match(result.stdout, /Natural-language policies compiled into executable permissions/);
});

test("strict mode fails while any release-baseline capability lacks complete proof", () => {
  const result = spawnSync(
    process.execPath,
    ["scripts/company-os-capability-proof.mjs", "--strict", "--now", "2026-09-12T12:00:00.000Z"],
    { cwd: ROOT, encoding: "utf8" },
  );

  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /Fail-closed proof verdict: \*\*fail\*\*/);
  assert.match(result.stdout, /\*\*12\*\* baseline capabilities still failing proof requirements/);
});

test("the CLI writes equivalent machine-readable and buyer-readable artifacts", () => {
  const directory = mkdtempSync(join(tmpdir(), "company-os-capability-proof-"));
  try {
    const jsonPath = join(directory, "proof.json");
    const markdownPath = join(directory, "proof.md");
    const result = spawnSync(
      process.execPath,
      [
        "scripts/company-os-capability-proof.mjs",
        "--now", "2026-09-12T12:00:00.000Z",
        "--json", jsonPath,
        "--markdown", markdownPath,
      ],
      { cwd: ROOT, encoding: "utf8" },
    );

    assert.equal(result.status, 0, result.stderr);
    const report = JSON.parse(readFileSync(jsonPath, "utf8"));
    assert.equal(report.schema, "hsm.company_os.capability_proof_report.v1");
    assert.equal(report.counts.audience_scenarios, 108);
    assert.match(readFileSync(markdownPath, "utf8"), /# Company OS Capability Proof Ledger/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

for (const mutation of ["malformed", "duplicate", "unmapped"]) {
  test(`audience mappings fail closed when ${mutation}`, () => {
    const directory = mkdtempSync(join(tmpdir(), "company-os-capability-proof-invalid-"));
    try {
      const path = join(directory, "audiences.json");
      if (mutation === "malformed") {
        writeFileSync(path, "{not-json");
      } else {
        const manifest = JSON.parse(readFileSync(resolve(ROOT, "config/company-os-capability-proof-audiences.v1.json"), "utf8"));
        if (mutation === "duplicate") manifest.capabilityMappings.push(structuredClone(manifest.capabilityMappings[0]));
        if (mutation === "unmapped") manifest.capabilityMappings.pop();
        writeFileSync(path, JSON.stringify(manifest));
      }

      assert.throws(
        () => buildCapabilityProofReport({ rootDir: ROOT, paths: { audiences: path } }),
        mutation === "malformed" ? /malformed JSON/ : mutation === "duplicate" ? /duplicate id/ : /has no audience mapping/,
      );
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });
}
