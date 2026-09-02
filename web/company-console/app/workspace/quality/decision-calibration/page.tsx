"use client";

import { useMemo, useState } from "react";
import { AlertTriangle, CheckCircle2, Clock3, DollarSign, Gauge, ShieldX } from "lucide-react";
import { Card, CardContent, CardHeader, CardTitle } from "@/app/components/ui/card";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import {
  useTraceRouterCalibration,
  type CalibrationCohort,
} from "@/app/lib/trace-router-calibration";

function percent(value: number | null | undefined): string {
  return value == null ? "—" : `${(value * 100).toFixed(1)}%`;
}

function decimal(value: number | null | undefined, digits = 3): string {
  return value == null ? "—" : value.toFixed(digits);
}

function compactDigest(value: string | null | undefined): string {
  if (!value) return "unavailable";
  return value.length > 22 ? `${value.slice(0, 14)}…${value.slice(-6)}` : value;
}

function humanize(value: string): string {
  return value.replaceAll("_", " ");
}

function statusTone(status: string): string {
  if (status === "held_out_calibrated") {
    return "border-emerald-200 bg-emerald-50 text-emerald-700";
  }
  if (status.startsWith("descriptive")) {
    return "border-blue-200 bg-blue-50 text-blue-700";
  }
  return "border-amber-200 bg-amber-50 text-amber-800";
}

function MetricCard({
  icon: Icon,
  label,
  value,
  detail,
}: {
  icon: typeof Gauge;
  label: string;
  value: string;
  detail: string;
}) {
  return (
    <Card className="border-[color:var(--apple-separator)]">
      <CardContent className="p-4">
        <div className="flex items-center justify-between gap-3">
          <p className="text-[11px] font-semibold uppercase tracking-[0.08em] text-muted-foreground">
            {label}
          </p>
          <Icon className="h-4 w-4 text-muted-foreground" aria-hidden="true" />
        </div>
        <p className="mt-3 text-2xl font-semibold text-foreground">{value}</p>
        <p className="mt-1 text-xs text-muted-foreground">{detail}</p>
      </CardContent>
    </Card>
  );
}

function CalibrationBins({ cohort }: { cohort: CalibrationCohort }) {
  const populated = cohort.observedOnlyMetrics.bins.filter((bin) => bin.count > 0);
  if (populated.length === 0) {
    return <p className="text-xs text-muted-foreground">No observed evaluation bins yet.</p>;
  }
  return (
    <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-5" aria-label="Calibration bins">
      {populated.map((bin) => (
        <div key={bin.index} className="rounded-lg border border-[color:var(--apple-separator)] p-2.5">
          <p className="font-mono text-[10px] text-muted-foreground">
            {Math.round(bin.lowerInclusive * 100)}–
            {bin.includesOne ? "100" : Math.round((bin.upperExclusive ?? 1) * 100)}%
          </p>
          <p className="mt-1 text-xs text-foreground">
            predicted {percent(bin.meanProbability)}
          </p>
          <p className="text-xs text-muted-foreground">observed {percent(bin.eventRate)}</p>
          <p className="mt-1 font-mono text-[10px] text-muted-foreground">n={bin.count}</p>
        </div>
      ))}
    </div>
  );
}

export default function DecisionCalibrationPage() {
  const { apiBase, companyId } = useWorkspace();
  const [windowDays, setWindowDays] = useState(30);
  const [leftPolicy, setLeftPolicy] = useState("");
  const [rightPolicy, setRightPolicy] = useState("");
  const reportQuery = useTraceRouterCalibration(apiBase, companyId, { windowDays });
  const comparisonReady = Boolean(leftPolicy && rightPolicy && leftPolicy !== rightPolicy);
  const comparisonQuery = useTraceRouterCalibration(apiBase, comparisonReady ? companyId : null, {
    windowDays,
    policyDigest: leftPolicy,
    comparePolicyDigest: rightPolicy,
  });
  const report = reportQuery.data;
  const policies = useMemo(
    () =>
      Array.from(
        new Set(
          (report?.cohorts ?? [])
            .map((cohort) => cohort.policyDigest)
            .filter((digest) => digest !== "unavailable"),
        ),
      ).sort(),
    [report],
  );
  const primary = report?.cohorts[0];

  if (!companyId) {
    return <p className="pc-page-desc">Select a company workspace to inspect decision calibration.</p>;
  }

  return (
    <div className="space-y-5" data-testid="trace-router-calibration-dashboard">
      <section className="rounded-xl border border-[color:var(--apple-separator)] bg-white p-5">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="max-w-3xl">
            <p className="pc-page-eyebrow">Decision evidence</p>
            <h1 className="pc-page-title mt-1">Route-label calibration</h1>
            <p className="pc-page-desc mt-2">
              Measures whether Trace Router probabilities match later route complexity. This is not
              a probability of business success, model quality, or causal uplift.
            </p>
          </div>
          <label className="text-xs text-muted-foreground">
            Window
            <select
              className="ml-2 rounded-md border border-[color:var(--apple-separator)] bg-white px-2 py-1.5 text-foreground"
              value={windowDays}
              onChange={(event) => setWindowDays(Number(event.target.value))}
            >
              <option value={7}>7 days</option>
              <option value={30}>30 days</option>
              <option value={90}>90 days</option>
              <option value={180}>180 days</option>
            </select>
          </label>
        </div>
        <div className="mt-4 flex items-start gap-2 rounded-lg border border-amber-200 bg-amber-50 p-3 text-xs text-amber-900">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" aria-hidden="true" />
          <p>
            “Chronological evaluation” remains descriptive until the policy artifact proves its
            training cutoff predates the evaluation slice. Missing outcomes and spend remain unknown,
            never zero.
          </p>
        </div>
      </section>

      {reportQuery.isLoading ? (
        <p className="text-sm text-muted-foreground">Loading immutable decision evidence…</p>
      ) : reportQuery.error ? (
        <Card className="border-red-200 bg-red-50">
          <CardContent className="p-4 text-sm text-red-700">
            {reportQuery.error instanceof Error ? reportQuery.error.message : "Calibration report failed."}
          </CardContent>
        </Card>
      ) : report ? (
        <>
          <section className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
            <MetricCard
              icon={CheckCircle2}
              label="Observed outcomes"
              value={String(report.summary.observed)}
              detail={`${report.summary.censored} censored · ${report.summary.decisions} decisions`}
            />
            <MetricCard
              icon={Gauge}
              label="Brier score"
              value={decimal(primary?.observedOnlyMetrics.brierScore)}
              detail="Lower is better · P(substantive route event)"
            />
            <MetricCard
              icon={Clock3}
              label="Calibration error"
              value={decimal(primary?.observedOnlyMetrics.expectedCalibrationError)}
              detail="10 equal-width evaluation bins"
            />
            <MetricCard
              icon={ShieldX}
              label="Fallback rate"
              value={percent(report.summary.fallbackRate)}
              detail={`${Object.keys(report.summary.fallbackReasons).length} reason codes observed`}
            />
          </section>

          <Card className="border-[color:var(--apple-separator)]">
            <CardHeader className="pb-2">
              <CardTitle className="text-base">Policy and risk cohorts</CardTitle>
            </CardHeader>
            <CardContent className="space-y-4">
              {report.truncated ? (
                <p className="rounded-md border border-red-200 bg-red-50 p-2 text-xs text-red-700">
                  The row cap truncated this report. No cohort can be called calibrated.
                </p>
              ) : null}
              {report.cohorts.length === 0 ? (
                <p className="text-sm text-muted-foreground">No Trace Router decisions in this window.</p>
              ) : (
                report.cohorts.map((cohort) => (
                  <article
                    key={`${cohort.policyDigest}:${cohort.riskSlice}:${cohort.gateSlice}`}
                    className="rounded-lg border border-[color:var(--apple-separator)] p-4"
                  >
                    <div className="flex flex-wrap items-start justify-between gap-3">
                      <div>
                        <p className="font-mono text-xs text-foreground" title={cohort.policyDigest}>
                          {compactDigest(cohort.policyDigest)}
                        </p>
                        <p className="mt-1 text-xs text-muted-foreground">
                          risk {humanize(cohort.riskSlice)} · gate {humanize(cohort.gateSlice)} · {cohort.decisionCount} decisions
                        </p>
                        <p className="mt-1 text-[11px] text-muted-foreground">
                          holdout {humanize(cohort.modelHoldoutStatus)} · {cohort.modelHoldoutReasonCodes.map(humanize).join(", ")}
                        </p>
                      </div>
                      <span className={`rounded-full border px-2.5 py-1 text-[10px] font-semibold ${statusTone(cohort.status)}`}>
                        {humanize(cohort.status)}
                      </span>
                    </div>
                    <dl className="mt-4 grid gap-3 text-xs sm:grid-cols-4">
                      <div><dt className="text-muted-foreground">Evaluation support</dt><dd className="mt-1 font-mono">{cohort.support.observedEvaluation} / {cohort.support.minimumObservedEvaluation}</dd></div>
                      <div><dt className="text-muted-foreground">Positive / negative</dt><dd className="mt-1 font-mono">{cohort.support.positiveEvents} / {cohort.support.negativeEvents}</dd></div>
                      <div><dt className="text-muted-foreground">Brier / ECE</dt><dd className="mt-1 font-mono">{decimal(cohort.observedOnlyMetrics.brierScore)} / {decimal(cohort.observedOnlyMetrics.expectedCalibrationError)}</dd></div>
                      <div><dt className="text-muted-foreground">Artifact</dt><dd className="mt-1 font-mono" title={cohort.artifactDigest}>{compactDigest(cohort.artifactDigest)}</dd></div>
                    </dl>
                    <div className="mt-4"><CalibrationBins cohort={cohort} /></div>
                  </article>
                ))
              )}
            </CardContent>
          </Card>

          <section className="grid gap-3 lg:grid-cols-2">
            <Card className="border-[color:var(--apple-separator)]">
              <CardHeader className="pb-2"><CardTitle className="text-base">Outcomes, fallbacks, and completeness</CardTitle></CardHeader>
              <CardContent className="grid gap-4 text-xs sm:grid-cols-2">
                <div>
                  <p className="font-semibold text-foreground">Fallback reasons</p>
                  <ul className="mt-2 space-y-1 text-muted-foreground">
                    {Object.entries(report.summary.fallbackReasons).map(([reason, count]) => <li key={reason}>{humanize(reason)}: {count}</li>)}
                    {Object.keys(report.summary.fallbackReasons).length === 0 ? <li>None observed</li> : null}
                  </ul>
                </div>
                <div>
                  <p className="font-semibold text-foreground">Censoring reasons</p>
                  <ul className="mt-2 space-y-1 text-muted-foreground">
                    {Object.entries(report.summary.censoringReasons).map(([reason, count]) => <li key={reason}>{humanize(reason)}: {count}</li>)}
                    {Object.keys(report.summary.censoringReasons).length === 0 ? <li>None observed</li> : null}
                  </ul>
                </div>
                <div className="rounded-lg bg-[color:var(--apple-surface-2)] p-3">
                  <DollarSign className="h-4 w-4 text-muted-foreground" aria-hidden="true" />
                  <p className="mt-2 font-semibold text-foreground">Cost evidence</p>
                  <p className="mt-1 text-muted-foreground">{report.summary.cost.completeDecisions} complete · {report.summary.cost.unknownDecisions} unknown</p>
                  <p className="mt-1 font-mono">mean ${decimal(report.summary.cost.meanCompleteCostUsd, 4)}</p>
                </div>
                <div className="rounded-lg bg-[color:var(--apple-surface-2)] p-3">
                  <Clock3 className="h-4 w-4 text-muted-foreground" aria-hidden="true" />
                  <p className="mt-2 font-semibold text-foreground">Latency evidence</p>
                  <p className="mt-1 text-muted-foreground">gateway {report.summary.latency.gatewayCompleteDecisions} · run {report.summary.latency.runCompleteDecisions}</p>
                  <p className="mt-1 font-mono">gateway {decimal(report.summary.latency.meanGatewayLatencyMs, 0)} ms</p>
                </div>
              </CardContent>
            </Card>

            <Card className="border-[color:var(--apple-separator)]" data-testid="expected-loss-shadow-card">
              <CardHeader className="pb-2"><CardTitle className="text-base">Expected loss · shadow only</CardTitle></CardHeader>
              <CardContent className="space-y-3 text-sm">
                <div className="flex items-center justify-between gap-3">
                  <span className="rounded-full border border-amber-200 bg-amber-50 px-2.5 py-1 text-[10px] font-semibold text-amber-800">
                    {humanize(report.expectedLossShadow.status)}
                  </span>
                  <span className="font-mono text-[10px] text-muted-foreground">authority: none</span>
                </div>
                <p className="text-muted-foreground">
                  Route-label probabilities cannot stand in for probability of an acceptable outcome.
                  Ranking stays unavailable until a separately held-out outcome model and unit policy exist.
                </p>
                <ul className="space-y-1 text-xs text-amber-800">
                  {report.expectedLossShadow.reasonCodes.map((reason) => <li key={reason}>• {humanize(reason)}</li>)}
                </ul>
                <p className="font-mono text-[10px] text-muted-foreground">
                  routing=false · admission=false · promotion=false · gates=false
                </p>
              </CardContent>
            </Card>
          </section>

          <Card className="border-[color:var(--apple-separator)]" data-testid="immutable-policy-comparison">
            <CardHeader className="pb-2"><CardTitle className="text-base">Compare immutable policy evidence</CardTitle></CardHeader>
            <CardContent className="space-y-4">
              <p className="text-xs text-muted-foreground">
                Select exact policy digests. Deltas compare matching risk and gate slices and are descriptive, not causal.
              </p>
              <div className="grid gap-3 sm:grid-cols-2">
                <select className="rounded-md border border-[color:var(--apple-separator)] bg-white px-3 py-2 text-xs" value={leftPolicy} onChange={(event) => setLeftPolicy(event.target.value)}>
                  <option value="">Left policy digest</option>
                  {policies.map((policy) => <option key={policy} value={policy}>{compactDigest(policy)}</option>)}
                </select>
                <select className="rounded-md border border-[color:var(--apple-separator)] bg-white px-3 py-2 text-xs" value={rightPolicy} onChange={(event) => setRightPolicy(event.target.value)}>
                  <option value="">Right policy digest</option>
                  {policies.map((policy) => <option key={policy} value={policy}>{compactDigest(policy)}</option>)}
                </select>
              </div>
              {comparisonReady && comparisonQuery.isLoading ? <p className="text-xs text-muted-foreground">Building exact comparison…</p> : null}
              {comparisonQuery.data?.comparison?.comparisons.map((item) => (
                <div key={`${item.riskSlice}:${item.gateSlice}`} className="rounded-lg border border-[color:var(--apple-separator)] p-3 text-xs">
                  <p className="font-semibold text-foreground">risk {humanize(item.riskSlice)} · gate {humanize(item.gateSlice)}</p>
                  <p className="mt-2 font-mono text-muted-foreground">Δ Brier {decimal(item.descriptiveDeltaRightMinusLeft.brierScore)} · Δ ECE {decimal(item.descriptiveDeltaRightMinusLeft.expectedCalibrationError)}</p>
                  <p className="mt-1 font-mono text-[10px] text-muted-foreground">{compactDigest(item.left.artifactDigest)} → {compactDigest(item.right.artifactDigest)}</p>
                </div>
              ))}
              {comparisonReady && comparisonQuery.data?.comparison?.comparisons.length === 0 ? <p className="text-xs text-amber-800">No identical risk/gate slice exists for both policies.</p> : null}
            </CardContent>
          </Card>

          <p className="font-mono text-[10px] text-muted-foreground" title={report.artifactDigest}>
            report {compactDigest(report.artifactDigest)} · as of {new Date(report.asOf).toLocaleString()}
          </p>
        </>
      ) : null}
    </div>
  );
}
