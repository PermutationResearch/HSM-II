import assert from "node:assert/strict";
import test from "node:test";
import { readRollbackBinding, rollbackSubmission } from "../app/lib/runtime-policy-rollback.ts";

test("restoration uses exact server-authored generation and digests", () => {
  const binding = readRollbackBinding({ version_id: "generation", expected_candidate_digest: `sha256:${"1".repeat(64)}`, expected_baseline_digest: `sha256:${"2".repeat(64)}` });
  assert.deepEqual(rollbackSubmission(binding, "  observed regression  "), { reason: "observed regression", expected_candidate_digest: binding.expected_candidate_digest, expected_baseline_digest: binding.expected_baseline_digest });
  assert.equal(binding.version_id, "generation");
});

test("legacy unbound projection cannot offer restoration", () => {
  assert.equal(readRollbackBinding({ version_id: "generation" }), undefined);
  assert.equal(readRollbackBinding(null), undefined);
});

test("restoration requires a human explanation", () => {
  assert.throws(() => rollbackSubmission({ version_id: "generation", expected_candidate_digest: "candidate", expected_baseline_digest: "baseline" }, " "), /Explain why/);
});
