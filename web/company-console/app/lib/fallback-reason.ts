/** Enumerated harness/worker fallback reasons (metrics + TurnPlan). */
export const FALLBACK_REASONS = [
  "harness_unhealthy",
  "harness_timeout",
  "harness_error",
  "stream_init_failed",
  "executor_unreachable",
  "backend_unsupported",
  "canonical_run_disabled",
  "canonical_run_incomplete",
] as const;

export type FallbackReason = (typeof FALLBACK_REASONS)[number];

export function isFallbackReason(v: string): v is FallbackReason {
  return (FALLBACK_REASONS as readonly string[]).includes(v);
}

export function normalizeFallbackReason(raw: string): FallbackReason {
  const s = raw.trim().toLowerCase();
  if (s.startsWith("harness_error")) return "harness_error";
  if (s.startsWith("harness_unhealthy") || s === "harness_down") return "harness_unhealthy";
  if (s.startsWith("harness_timeout")) return "harness_timeout";
  if (s.startsWith("executor")) return "executor_unreachable";
  if (s.startsWith("canonical_run_disabled")) return "canonical_run_disabled";
  if (s.startsWith("canonical_run_incomplete")) return "canonical_run_incomplete";
  if (s.startsWith("stream_init")) return "stream_init_failed";
  if (s.startsWith("backend")) return "backend_unsupported";
  return "harness_error";
}
