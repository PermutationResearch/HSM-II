import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  analyzeProcedurePair,
  buildPolicyConflictProofReport,
} from "./company-os-policy-conflict-proof.mjs";

const ROOT = resolve(new URL("..", import.meta.url).pathname);

test("structured Markdown clauses produce exact conflicts while explicit overrides remain compatible", () => {
  const left = {
    path: "current.md",
    markdown: [
      "# Current procedure",
      "",
      "```company-os-policy",
      JSON.stringify({
        id: "current-notify",
        subject: "incident.disclosure",
        effect: { type: "require_action", action: "notify_customer" },
        when: { severity: ["high"] },
        statement: "Notify the customer after a high-severity incident is confirmed."
      }, null, 2),
      "```",
      "",
      "```company-os-policy",
      JSON.stringify({
        id: "general-export-ban",
        subject: "records.export",
        effect: { type: "forbid_action", action: "export_records" },
        when: { classification: ["restricted"] },
        statement: "Restricted records must not be exported."
      }, null, 2),
      "```",
    ].join("\n"),
  };
  const right = {
    path: "proposed.md",
    markdown: [
      "# Proposed procedure",
      "",
      "```company-os-policy",
      JSON.stringify({
        id: "proposed-notify-hold",
        subject: "incident.disclosure",
        effect: { type: "forbid_action", action: "notify_customer" },
        when: { severity: ["high"] },
        statement: "Do not notify the customer before executive review."
      }, null, 2),
      "```",
      "",
      "```company-os-policy",
      JSON.stringify({
        id: "emergency-export",
        subject: "records.export",
        effect: { type: "require_action", action: "export_records" },
        when: { classification: ["restricted"], emergency: ["declared"] },
        overrides: ["general-export-ban"],
        statement: "Export the minimum restricted record set during a declared emergency."
      }, null, 2),
      "```",
    ].join("\n"),
  };

  const result = analyzeProcedurePair({ left, right });

  assert.equal(result.conflicts.length, 1);
  assert.equal(result.conflicts[0].left_rule_id, "current-notify");
  assert.equal(result.conflicts[0].right_rule_id, "proposed-notify-hold");
  assert.equal(result.conflicts[0].kind, "required_and_forbidden_action");
  assert.deepEqual(result.conflicts[0].citations.map(({ path }) => path), ["current.md", "proposed.md"]);
  assert.ok(result.conflicts[0].citations.every(({ line_start, line_end }) => line_start > 0 && line_end >= line_start));
  assert.deepEqual(result.resolved_overlaps, [{
    left_rule_id: "general-export-ban",
    right_rule_id: "emergency-export",
    resolution: "explicit_override",
  }]);
});

test("disjoint required ranges conflict only when their operating conditions overlap", () => {
  const procedure = (path, rule) => ({
    path,
    markdown: `# Procedure\n\n\`\`\`company-os-policy\n${JSON.stringify(rule, null, 2)}\n\`\`\`\n`,
  });
  const left = procedure("cold-chain.md", {
    id: "storage-current",
    subject: "medicine.storage",
    effect: { type: "set_range", property: "temperature_celsius", min: 2, max: 8 },
    when: { product: ["vaccine"], state: ["in_storage"] },
    statement: "Store vaccines between 2°C and 8°C."
  });
  const overlapping = procedure("warehouse-proposed.md", {
    id: "storage-proposed",
    subject: "medicine.storage",
    effect: { type: "set_range", property: "temperature_celsius", min: 10, max: 15 },
    when: { product: ["vaccine"] },
    statement: "Store vaccines between 10°C and 15°C."
  });
  const disjoint = procedure("ambient-proposed.md", {
    id: "ambient-proposed",
    subject: "medicine.storage",
    effect: { type: "set_range", property: "temperature_celsius", min: 10, max: 15 },
    when: { product: ["tablet"] },
    statement: "Store tablets between 10°C and 15°C."
  });

  assert.equal(analyzeProcedurePair({ left, right: overlapping }).conflicts[0].kind, "disjoint_required_ranges");
  assert.equal(analyzeProcedurePair({ left, right: disjoint }).conflicts.length, 0);
});

test("the reference proof pack passes across three verticals without promoting any proposal", () => {
  const report = buildPolicyConflictProofReport({
    rootDir: ROOT,
    now: new Date("2026-09-13T12:00:00.000Z"),
  });

  assert.equal(report.schema, "hsm.company_os.policy_conflict_proof_report.v1");
  assert.equal(report.status, "pass");
  assert.deepEqual(report.verticals, ["financial_services", "healthcare", "logistics"]);
  assert.deepEqual(report.counts, {
    cases: 3,
    expected_conflicts: 6,
    detected_conflicts: 6,
    true_positives: 6,
    false_positives: 0,
    false_negatives: 0,
    protected_non_conflicts: 6,
    protected_non_conflict_violations: 0,
    draft_control_proposals: 6,
  });
  assert.deepEqual(report.metrics, { precision: 1, recall: 1, critical_recall: 1 });
  assert.ok(report.cases.every((item) => item.status === "pass"));
  assert.deepEqual(report.source_identities.engine.path, "scripts/company-os-policy-conflict-proof.mjs");
  assert.match(report.source_identities.engine.sha256, /^sha256:[a-f0-9]{64}$/);
  assert.ok(report.control_proposals.every((proposal) =>
    proposal.status === "draft_not_approved"
    && proposal.authority === "none"
    && proposal.source_digests.engine === report.source_identities.engine.sha256
  ));
});

test("the strict CLI prints a passing synthetic proof without claiming natural-language or publication authority", () => {
  const result = spawnSync(
    process.execPath,
    ["scripts/company-os-policy-conflict-proof.mjs", "--strict", "--now", "2026-09-13T12:00:00.000Z"],
    { cwd: ROOT, encoding: "utf8" },
  );

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /^# Company OS Policy Conflict Proof/m);
  assert.match(result.stdout, /3 verticals/);
  assert.match(result.stdout, /6 expected conflicts/);
  assert.match(result.stdout, /arbitrary prose is not interpreted/i);
  assert.match(result.stdout, /draft—not approved, published, or authoritative/i);
});

test("a missed gold critical conflict makes the proof fail closed", () => {
  const directory = mkdtempSync(join(tmpdir(), "company-os-policy-conflict-"));
  try {
    const manifest = JSON.parse(readFileSync(resolve(ROOT, "fixtures/company-os-policy-conflict-proof/manifest.v1.json"), "utf8"));
    manifest.cases[0].expectedConflicts.push({ pair: "missing-left::missing-right", severity: "critical" });
    const manifestPath = join(directory, "manifest.json");
    writeFileSync(manifestPath, JSON.stringify(manifest));

    const report = buildPolicyConflictProofReport({ rootDir: ROOT, manifestPath });

    assert.equal(report.status, "fail");
    assert.equal(report.counts.false_negatives, 1);
    assert.ok(report.metrics.critical_recall < 1);
    assert.match(report.decision_failures.join(" "), /critical recall/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("unknown gold severity cannot weaken the critical-recall gate", () => {
  const directory = mkdtempSync(join(tmpdir(), "company-os-policy-conflict-severity-"));
  try {
    const manifest = JSON.parse(readFileSync(resolve(ROOT, "fixtures/company-os-policy-conflict-proof/manifest.v1.json"), "utf8"));
    manifest.cases[0].expectedConflicts[0].severity = "urgent";
    const manifestPath = join(directory, "manifest.json");
    writeFileSync(manifestPath, JSON.stringify(manifest));

    assert.throws(
      () => buildPolicyConflictProofReport({ rootDir: ROOT, manifestPath }),
      /unsupported severity urgent/,
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
