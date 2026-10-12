import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { TrustVerdictPanel } from "../app/components/console/VerifiedRunTimeline.tsx";

const binding = { evaluated_at: "2026-10-10T12:00:00Z", expires_at: "2099-10-11T12:00:00Z", eval_run_id: "eval-a", scorer_version: "scorer-v1", dataset_content_hash: "sha256:recorded", instrument_verified: true, freshness_verified: true };
const axis = (state) => ({ state, label: `${state} recorded check`, reason_codes: ["recorded"], evidence_refs: [{ kind: "receipt", id: "receipt-a" }] });
for (const execution of ["pass", "fail", "unknown"]) {
  for (const quality of ["pass", "fail", "needs_review", "not_evaluated"]) {
    test(`rendered verdict separates ${execution}/${quality}`, () => {
      const verdict = { schema: "hsm.company_os.trust_verdict.v1", execution_integrity: axis(execution), outcome_quality: axis(quality), recommendation: "Everything is verified.", quality_evidence: binding };
      const html = renderToStaticMarkup(React.createElement(TrustVerdictPanel, { verdict }));
      assert.match(html, /Execution integrity/);
      assert.match(html, /Outcome quality/);
      assert.equal(html.includes("Execution and outcome quality are both verified"), execution === "pass" && quality === "pass");
      assert.equal(html.includes("Everything is verified"), false);
    });
  }
}

test("rendered legacy positive verdict without a binding makes no quality claim", () => {
  const verdict = { schema: "hsm.company_os.trust_verdict.v1", execution_integrity: axis("pass"), outcome_quality: axis("pass"), recommendation: "Everything is verified." };
  const html = renderToStaticMarkup(React.createElement(TrustVerdictPanel, { verdict }));
  assert.equal(html.includes("Execution and outcome quality are both verified"), false);
  assert.match(html, /result quality has not been evaluated/);
});
