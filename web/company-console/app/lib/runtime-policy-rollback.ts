import { isRecordValue, isStringValue, type JsonValue } from "./json-value";

export type RuntimePolicyRollbackBinding = {
  version_id: string;
  expected_candidate_digest: string;
  expected_baseline_digest: string;
};

export function readRollbackBinding(value: JsonValue | undefined): RuntimePolicyRollbackBinding | undefined {
  if (!isRecordValue(value)) return undefined;
  const row = value;
  if (!isStringValue(row.version_id) || !row.version_id
    || !isStringValue(row.expected_candidate_digest) || !/^sha256:[0-9a-f]{64}$/.test(row.expected_candidate_digest)
    || !isStringValue(row.expected_baseline_digest) || !/^sha256:[0-9a-f]{64}$/.test(row.expected_baseline_digest)) return undefined;
  return {
    version_id: row.version_id,
    expected_candidate_digest: row.expected_candidate_digest,
    expected_baseline_digest: row.expected_baseline_digest,
  };
}

export function rollbackSubmission(binding: RuntimePolicyRollbackBinding, reason: string) {
  const explanation = reason.trim();
  if (!explanation) throw new Error("Explain why this policy should be restored.");
  return {
    reason: explanation,
    expected_candidate_digest: binding.expected_candidate_digest,
    expected_baseline_digest: binding.expected_baseline_digest,
  };
}
