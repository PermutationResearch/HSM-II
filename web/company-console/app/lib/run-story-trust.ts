import { isRecordValue, isStringValue } from "./json-value";
import type { RunTrustAxis, RunTrustVerdict } from "./run-story";

function projectAxis(axis: RunTrustAxis | undefined, allowed: readonly string[], fallback: RunTrustAxis["state"]): RunTrustAxis {
  const complete = axis && isStringValue(axis.label) && axis.label.trim()
    && Array.isArray(axis.reason_codes) && axis.reason_codes.length > 0
    && axis.reason_codes.every((reason) => isStringValue(reason) && reason.trim())
    && Array.isArray(axis.evidence_refs)
    && axis.evidence_refs.every((ref) => isRecordValue(ref) && isStringValue(ref.kind) && ref.kind.trim() && isStringValue(ref.id) && ref.id.trim());
  if (!axis || !allowed.includes(axis.state) || !complete || (axis.state === "pass" && axis.evidence_refs.length === 0)) {
    return { state: fallback, label: "Evidence is not available or is malformed", reason_codes: ["trust_projection_invalid"], evidence_refs: [] };
  }
  return axis;
}

/** Display guidance comes from validated axes; recorded provenance is never replaced by a client clock. */
export function trustPresentation(trust: RunTrustVerdict | undefined) {
  const valid = trust?.schema === "hsm.company_os.trust_verdict.v1";
  const executionIntegrity = projectAxis(valid ? trust.execution_integrity : undefined, ["pass", "fail", "unknown"], "unknown");
  let outcomeQuality = projectAxis(valid ? trust.outcome_quality : undefined, ["pass", "fail", "needs_review", "not_evaluated"], "not_evaluated");
  const qualityEvidence = valid ? trust.quality_evidence ?? null : null;
  const bindingVerified = qualityEvidence && isRecordValue(qualityEvidence)
    && qualityEvidence.instrument_verified === true && qualityEvidence.freshness_verified === true
    && [qualityEvidence.evaluated_at, qualityEvidence.expires_at, qualityEvidence.eval_run_id,
      qualityEvidence.scorer_version, qualityEvidence.dataset_content_hash].every((value) => isStringValue(value) && value.trim());
  if (outcomeQuality.state !== "not_evaluated" && !bindingVerified) {
    outcomeQuality = { ...outcomeQuality, state: "not_evaluated", label: "Quality evidence is missing, stale, or its instrument binding is unverified", reason_codes: ["quality_binding_unverified"] };
  }
  const resultChecked = executionIntegrity.state === "pass" && outcomeQuality.state === "pass";
  const recommendation = executionIntegrity.state === "fail"
    ? "Do not trust the result until execution-settlement evidence is repaired."
    : executionIntegrity.state === "unknown"
      ? "Wait for or inspect canonical settlement before relying on the result."
      : resultChecked
        ? "Execution and outcome quality are both verified for this run."
        : outcomeQuality.state === "fail"
          ? "Execution is verified, but the result failed quality evaluation."
          : outcomeQuality.state === "needs_review"
            ? "Execution is verified; review the quality evidence before accepting the result."
            : "Execution is verified; result quality has not been evaluated.";
  return { executionIntegrity, outcomeQuality, recommendation, resultChecked, qualityEvidence };
}
