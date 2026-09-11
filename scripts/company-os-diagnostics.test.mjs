import test from "node:test";
import assert from "node:assert/strict";
import {
  buildCompleteSnapshot,
  normalizeBenchmarkComparison,
  normalizeCargoMessages,
  normalizeTyGitLab,
  sha256,
} from "./lib/company-os-diagnostic-adapters.mjs";

const artifact = { digest: sha256("value.add(item)\n"), lines: ["value.add(item)", ""] };

test("ty GitLab diagnostics preserve analyzer authority and exact source span", () => {
  const findings = normalizeTyGitLab([{
    check_name: "unresolved-attribute",
    description: "unresolved-attribute: Attribute `add` is not defined",
    severity: "major",
    location: { path: "scripts/a.py", positions: { begin: { line: 1, column: 7 }, end: { line: 1, column: 10 } } },
  }], new Map([["scripts/a.py", artifact]]));
  assert.deepEqual(findings[0].primary_span.start, { line: 1, column: 7 });
  assert.equal(findings[0].message, "Attribute `add` is not defined");
  assert.equal(findings[0].severity, "error");
  assert.equal(findings[0].code_frame.lines[0], "value.add(item)");
  assert.equal("explanation" in findings[0], false, "adapter must not invent an agent explanation");
});

test("Cargo compiler messages enter the same finding interface", () => {
  const message = JSON.stringify({
    reason: "compiler-message",
    message: {
      level: "error",
      message: "no method named `add`",
      code: { code: "E0599" },
      spans: [{ file_name: "src/lib.rs", line_start: 1, column_start: 7, line_end: 1, column_end: 10, is_primary: true }],
      children: [{ level: "help", message: "consider another method" }],
    },
  });
  const findings = normalizeCargoMessages(message, new Map([["src/lib.rs", artifact]]));
  assert.equal(findings[0].rule_id, "E0599");
  assert.equal(findings[0].primary_span.path, "src/lib.rs");
  assert.deepEqual(findings[0].help, ["consider another method"]);
});

test("failed benchmarks become diagnostics and a passing rerun becomes a clean snapshot", () => {
  const artifacts = new Map([["bench/workload.rs", artifact]]);
  const failed = normalizeBenchmarkComparison({
    schema_version: 1,
    status: "fail",
    metrics: [{
      name: "company_os.workflow_compile.latency_ns",
      base: 100,
      head: 112,
      delta: 0.12,
      status: "fail",
      reasons: ["regression 12.00% > 10.00%"],
    }],
  }, artifacts, "bench/workload.rs");
  assert.equal(failed.length, 1);
  assert.equal(failed[0].rule_id, "performance-regression");
  assert.equal(failed[0].primary_span.digest, artifact.digest);
  assert.match(failed[0].message, /12\.00%/);

  const passing = normalizeBenchmarkComparison({
    schema_version: 1,
    status: "pass",
    metrics: [{ name: "company_os.workflow_compile.latency_ns", status: "pass", reasons: [] }],
  }, artifacts, "bench/workload.rs");
  assert.deepEqual(passing, [], "complete passing output lets lifecycle projection close the finding");
  assert.throws(() => normalizeBenchmarkComparison({
    schema_version: 1,
    status: "pass",
    metrics: [{ name: "company_os.workflow_compile.latency_ns", status: "fail", reasons: [] }],
  }, artifacts, "bench/workload.rs"), /status disagrees/, "inconsistent output must not close findings");
});

test("absolute benchmark budgets retain their measured value in diagnostics", () => {
  const artifacts = new Map([["benchmarks/invoice.json", artifact]]);
  const findings = normalizeBenchmarkComparison({
    schema: "hsm.company_benchmark_result.v1",
    schema_version: 1,
    status: "fail",
    metrics: [{
      name: "invoice.cost_usd",
      unit: "USD",
      value: 0.075,
      delta: null,
      status: "fail",
      reasons: ["median 0.075 exceeds allowed maximum 0.05"],
    }],
  }, artifacts, "benchmarks/invoice.json");
  assert.equal(findings[0].rule_id, "benchmark-budget");
  assert.match(findings[0].message, /0\.075 USD/);
  assert.doesNotMatch(findings[0].message, /unknown amount/);
});

test("only evidence-linked complete snapshots can be produced", () => {
  const artifacts = new Map([["scripts/a.py", artifact]]);
  assert.throws(() => buildCompleteSnapshot({
    producer: "ty", workspaceRef: "repo", sourceRevision: "git:abc", idempotencyKey: "run:1",
    sourceDigest: sha256("manifest"), artifacts, findings: [],
  }), /rawOutputRef is required/);
  const snapshot = buildCompleteSnapshot({
    producer: "ty", workspaceRef: "repo", sourceRevision: "git:abc", idempotencyKey: "run:1",
    sourceDigest: sha256("manifest"), rawOutputRef: "evidence:ty:1",
    observedAt: "2026-09-10T00:00:00.000Z", artifacts, findings: [],
  });
  assert.equal(snapshot.snapshot_status, "complete");
  assert.match(snapshot.source_digest, /^sha256:[0-9a-f]{64}$/);
  assert.deepEqual(snapshot.findings, [], "a clean completed rerun is represented explicitly");
});
