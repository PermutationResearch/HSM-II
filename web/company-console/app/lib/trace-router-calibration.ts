import { useQuery } from "@tanstack/react-query";
import { companyOsUrl } from "@/app/lib/company-api-url";

export type CalibrationBin = {
  index: number;
  lowerInclusive: number;
  upperExclusive: number | null;
  includesOne: boolean;
  count: number;
  meanProbability: number | null;
  eventRate: number | null;
};

export type OperationalSummary = {
  decisions: number;
  forecastAvailable: number;
  observed: number;
  censored: number;
  fallbackRate: number | null;
  fallbackReasons: Record<string, number>;
  routeComplexityEvents: Record<string, number>;
  censoringReasons: Record<string, number>;
  cost: {
    completeDecisions: number;
    unknownDecisions: number;
    meanCompleteCostUsd: number | null;
    missingCountsAsZero: false;
  };
  latency: {
    gatewayCompleteDecisions: number;
    meanGatewayLatencyMs: number | null;
    runCompleteDecisions: number;
    meanRunWallClockLatencyMs: number | null;
  };
};

export type CalibrationCohort = {
  policyDigest: string;
  routerVersionId: string | null;
  riskSlice: string;
  gateSlice: string;
  status: string;
  targetEvent: string;
  scorerVersion: string;
  binningVersion: string;
  modelHoldoutStatus: "verified" | "unverified_training_cutoff";
  modelHoldoutReasonCodes: string[];
  chronologicalSplit: {
    version: string;
    ordering: string;
    referenceDecisions: number;
    evaluationDecisions: number;
    evaluationStartsAt: string | null;
  };
  support: {
    minimumObservedEvaluation: number;
    minimumPerClass: number;
    observedEvaluation: number;
    positiveEvents: number;
    negativeEvents: number;
    complete: boolean;
  };
  observedOnlyMetrics: {
    brierScore: number | null;
    expectedCalibrationError: number | null;
    bins: CalibrationBin[];
  };
  censoring: {
    evaluationCensored: number;
    byReason: Record<string, number>;
    missingCountsAsSuccess: false;
    missingCountsAsZero: false;
  };
  operational: OperationalSummary;
  decisionCount: number;
  decisionIds: string[];
  decisionIdDigest: string;
  artifactDigest: string;
};

export type PolicyComparison = {
  status: string;
  leftPolicyDigest: string;
  rightPolicyDigest: string;
  comparisons: Array<{
    riskSlice: string;
    gateSlice: string;
    left: { policyDigest: string; artifactDigest: string };
    right: { policyDigest: string; artifactDigest: string };
    descriptiveDeltaRightMinusLeft: {
      brierScore: number | null;
      expectedCalibrationError: number | null;
    };
    causalClaim: false;
  }>;
};

export type TraceRouterCalibrationReport = {
  schema: string;
  companyId: string;
  generatedAt: string;
  asOf: string;
  window: { start: string; endExclusive: string; days: number };
  recordLimit: number;
  truncated: boolean;
  target: {
    eventVersion: string;
    positiveClass: "substantive_rlm_event";
    meaning: "route_complexity_not_run_success";
  };
  summary: OperationalSummary;
  cohorts: CalibrationCohort[];
  comparison: PolicyComparison | null;
  expectedLossShadow: {
    schema: string;
    status: "not_evaluable" | "evaluable";
    mode: "shadow_only";
    authority: "none";
    outputUnit: "loss_points";
    advisoryOnly: true;
    reasonCodes: string[];
    ranking: unknown[] | null;
    changesRouting: false;
    changesAdmission: false;
    changesPromotion: false;
    changesPolicy: false;
    changesGates: false;
  };
  artifactDigest: string;
  changesRouting: false;
  changesAdmission: false;
  changesPromotion: false;
  notes: string[];
};

type CalibrationOptions = {
  windowDays?: number;
  policyDigest?: string;
  comparePolicyDigest?: string;
  riskSlice?: string;
};

export function useTraceRouterCalibration(
  apiBase: string,
  companyId: string | null,
  options: CalibrationOptions = {},
) {
  const windowDays = options.windowDays ?? 30;
  return useQuery({
    queryKey: [
      "trace-router-calibration",
      apiBase,
      companyId,
      windowDays,
      options.policyDigest,
      options.comparePolicyDigest,
      options.riskSlice,
    ],
    enabled: Boolean(companyId),
    queryFn: async () => {
      const params = new URLSearchParams({ window_days: String(windowDays) });
      if (options.policyDigest) params.set("policy_digest", options.policyDigest);
      if (options.comparePolicyDigest) {
        params.set("compare_policy_digest", options.comparePolicyDigest);
      }
      if (options.riskSlice) params.set("risk_slice", options.riskSlice);
      const response = await fetch(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/trace-router/calibration?${params.toString()}`,
        ),
        { cache: "no-store" },
      );
      if (!response.ok) {
        const body = await response.json().catch(() => ({}));
        throw new Error(String(body?.error ?? `Calibration report failed (${response.status})`));
      }
      // SAFETY: the calibration endpoint is Company OS-owned and returns its
      // report contract as JSON; a non-OK status was already turned into an
      // error above, so only the endpoint's own success shape reaches here.
      return (await response.json()) as TraceRouterCalibrationReport;
    },
  });
}
