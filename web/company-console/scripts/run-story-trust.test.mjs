import assert from "node:assert/strict";
import test from "node:test";
import { trustPresentation } from "../app/lib/run-story-trust.ts";

const positive = "Execution and outcome quality are both verified for this run.";
const binding = { evaluated_at: "2026-10-10T12:00:00Z", expires_at: "2099-10-11T12:00:00Z", eval_run_id: "eval-a", scorer_version: "scorer-v1", dataset_content_hash: "sha256:recorded", instrument_verified: true, freshness_verified: true };
const axis = (state) => ({ state, label: "Recorded check", reason_codes: ["recorded"], evidence_refs: [{ kind: "receipt", id: "receipt-a" }] });
const verdict = (execution, quality) => ({ schema: "hsm.company_os.trust_verdict.v1", execution_integrity: axis(execution), outcome_quality: axis(quality), recommendation: positive, quality_evidence: binding });

for (const execution of ["pass", "fail", "unknown"]) {
  for (const quality of ["pass", "fail", "needs_review", "not_evaluated"]) {
    test(`trust guidance preserves separate axes: ${execution}/${quality}`, () => {
      const view = trustPresentation(verdict(execution, quality));
      const checked = execution === "pass" && quality === "pass";
      assert.equal(view.resultChecked, checked);
      assert.equal(view.recommendation === positive, checked);
    });
  }
}
test("malformed positive axes cannot retain a positive recommendation", () => {
  const trust = verdict("pass", "pass");
  trust.execution_integrity = { state: "pass" };
  const view = trustPresentation(trust);
  assert.equal(view.resultChecked, false);
  assert.notEqual(view.recommendation, positive);
});
test("stale or unverified binding downgrades quality without inventing provenance", () => {
  for (const freshness of [false, null]) {
    const trust = verdict("pass", "pass");
    trust.quality_evidence = { evaluated_at: "2026-09-06T12:00:00Z", expires_at: "2026-09-07T12:00:00Z", instrument_verified: true, freshness_verified: freshness };
    const view = trustPresentation(trust);
    assert.equal(view.resultChecked, false);
    assert.equal(view.outcomeQuality.state, "not_evaluated");
    assert.equal(view.qualityEvidence.evaluated_at, trust.quality_evidence.evaluated_at);
  }
  assert.equal(trustPresentation(verdict("pass", "pass")).qualityEvidence, binding);
});

test("malformed reference objects are downgraded instead of crashing the trust panel", () => {
  const trust = verdict("pass", "pass");
  trust.outcome_quality.evidence_refs = [null];
  const view = trustPresentation(trust);
  assert.equal(view.resultChecked, false);
  assert.equal(view.outcomeQuality.state, "not_evaluated");
});

test("a current binding preserves the recorded instrument; an incomplete binding cannot pass", () => {
  const trust = verdict("pass", "pass");
  trust.quality_evidence = { evaluated_at: "2026-09-06T12:00:00Z", expires_at: "2099-09-07T12:00:00Z", eval_run_id: "eval-a", scorer_version: "scorer-v1", dataset_content_hash: "sha256:recorded", instrument_verified: true, freshness_verified: true };
  assert.equal(trustPresentation(trust).resultChecked, true);
  delete trust.quality_evidence.scorer_version;
  assert.equal(trustPresentation(trust).resultChecked, false);
});

test("missing quality binding cannot claim an evaluated result", () => {
  for (const quality of ["pass", "fail", "needs_review"]) {
    for (const evidence of [undefined, null]) {
      const trust = { ...verdict("pass", quality), quality_evidence: evidence };
      const view = trustPresentation(trust);
      assert.equal(view.outcomeQuality.state, "not_evaluated", `${quality} with ${evidence}`);
      assert.equal(view.resultChecked, false);
      assert.equal(view.executionIntegrity.state, "pass");
      assert.equal(view.qualityEvidence, null);
    }
  }
});
