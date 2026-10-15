import { isJsonValue, isRecordValue, isNumberValue, isStringValue } from "@/app/lib/json-value";
/** Native Sentinel score scale is -100..100; confidence is a separate signal. */
export type ReputationSnapshot = {
  query: string; available: boolean; score: number | null; confidence: number | null;
  evidenceStatus: string; verdict: string; reasons: string[];
  route: "ready" | "review" | "approval"; error?: string;
};
export function parseSentinelReputation<T>(payload: T, ok = true, query = ""): ReputationSnapshot {
  const unavailable: ReputationSnapshot = { query, available: false, score: null, confidence: null,
    evidenceStatus: "unavailable", verdict: "unavailable", reasons: [], route: "review" };
  if (!ok || !isJsonValue(payload) || !isRecordValue(payload)) return unavailable;
  const value = payload;
  const { combinedScore: score, confidence, evidenceStatus, modelVersion, reasonCodes } = value;
  if (!isNumberValue(score) || !Number.isFinite(score) || score < -100 || score > 100 ||
      !isNumberValue(confidence) || !Number.isFinite(confidence) || confidence < 0 || confidence > 1 ||
      !isStringValue(evidenceStatus) || !["cold_start", "thin_file", "developing", "established"].includes(evidenceStatus) ||
      !isStringValue(modelVersion) || !modelVersion.trim() ||
      (reasonCodes !== undefined && (!Array.isArray(reasonCodes) || reasonCodes.some(r => !isStringValue(r))))) return unavailable;
  const immature = evidenceStatus === "cold_start" || evidenceStatus === "thin_file";
  const blocked = !immature && evidenceStatus === "established" && score <= -60 && confidence >= 0.8;
  const route = immature ? "review" : score <= -25 ? "approval" :
    evidenceStatus === "established" && score >= 20 && confidence >= 0.6 ? "ready" : "review";
  return { query, available: true, score, confidence, evidenceStatus, verdict: blocked ? "blocked" : route,
    reasons: Array.isArray(reasonCodes) ? reasonCodes.filter(isStringValue) : [], route };
}
