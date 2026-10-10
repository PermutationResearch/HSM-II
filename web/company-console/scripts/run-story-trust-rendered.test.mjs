import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { TrustVerdictPanel } from "../app/components/console/VerifiedRunTimeline.tsx";

const axis = (state) => ({ state, label: `${state} recorded check`, reason_codes: ["recorded"], evidence_refs: [{ kind: "receipt", id: "receipt-a" }] });
for (const execution of ["pass", "fail", "unknown"]) {
  for (const quality of ["pass", "fail", "needs_review", "not_evaluated"]) {
    test(`rendered verdict separates ${execution}/${quality}`, () => {
      const verdict = { schema: "hsm.company_os.trust_verdict.v1", execution_integrity: axis(execution), outcome_quality: axis(quality), recommendation: "Everything is verified." };
      const html = renderToStaticMarkup(React.createElement(TrustVerdictPanel, { verdict }));
      assert.match(html, /Execution integrity/);
      assert.match(html, /Outcome quality/);
      assert.equal(html.includes("Execution and outcome quality are both verified"), execution === "pass" && quality === "pass");
      assert.equal(html.includes("Everything is verified"), false);
    });
  }
}
