"use client";

/**
 * Scenario Lab workflow-economics report and comparison surface
 * (bead hsm-scenario-lab-workflow-economics-6jr.9).
 *
 * Rendering rules this component exists to enforce:
 * - Every figure is the persisted calculator value. Bars are decorative only
 *   (`aria-hidden`) and always sit beside the exact text.
 * - Unknown, partial, stale, and cancelled states are stated in text, never
 *   implied by a missing bar or an empty cell.
 * - Evidence state is carried by a written label, not by color alone.
 * - Comparison renders only when the two runs are rule-compatible.
 */

import { useId, useMemo, useState } from "react";
import { AlertTriangle, GitCompare, Info, ListTree } from "lucide-react";

import { Badge } from "@/app/components/ui/badge";
import { cn } from "@/app/lib/utils";
import type { JsonValue } from "@/app/lib/json-value";
import {
  barPercent,
  compareEconomicsReports,
  readEconomicsReport,
  reportAgeSeconds,
  valueText,
  type ComparisonRow,
  type EconomicsReportView,
  type EvidenceState,
  type OutputRow,
  type ValueView,
} from "./scenario-economics-model";

const EVIDENCE_STATE_STYLES = {
  observed: "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300",
  operator_supplied: "border-sky-500/40 bg-sky-500/10 text-sky-700 dark:text-sky-300",
  estimated: "border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-300",
  derived: "border-violet-500/40 bg-violet-500/10 text-violet-700 dark:text-violet-300",
  unknown: "border-destructive/50 bg-destructive/10 text-destructive",
} satisfies Record<EvidenceState, string>;

/** Written glyph so the state survives greyscale, color blindness, and screen readers. */
const EVIDENCE_STATE_GLYPHS = {
  observed: "●",
  operator_supplied: "◆",
  estimated: "▲",
  derived: "◇",
  unknown: "✕",
} satisfies Record<EvidenceState, string>;

function formatDuration(seconds: number | null): string {
  if (seconds === null) return "unknown";
  const abs = Math.abs(seconds);
  const magnitude =
    abs < 60
      ? `${abs}s`
      : abs < 3600
        ? `${Math.round(abs / 60)}m`
        : abs < 86_400
          ? `${Math.round(abs / 3600)}h`
          : `${Math.round(abs / 86_400)}d`;
  // A negative lag (evidence dated after calculation, or clock skew) is an
  // anomaly and must not read as an ordinary age.
  return seconds < 0 ? `anomalous (${magnitude} in the future)` : magnitude;
}

function EvidenceStateChip({ state, label }: { state: EvidenceState; label: string }) {
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-[11px] font-medium",
        EVIDENCE_STATE_STYLES[state],
      )}
    >
      <span aria-hidden="true">{EVIDENCE_STATE_GLYPHS[state]}</span>
      <span>{label}</span>
    </span>
  );
}

function ValueCell({ value, unit }: { value: ValueView; unit: OutputRow["unit"] }) {
  const text = valueText(value, unit);
  if (value.kind === "unknown") {
    return <span className="font-medium text-destructive">{text}</span>;
  }
  return <span className="font-mono tabular-nums text-foreground">{text}</span>;
}

function Notice({
  tone,
  title,
  children,
}: {
  tone: "warning" | "info" | "danger";
  title: string;
  children?: React.ReactNode;
}) {
  const styles =
    tone === "danger"
      ? "border-destructive/50 bg-destructive/10 text-destructive"
      : tone === "warning"
        ? "border-amber-500/50 bg-amber-500/10 text-amber-800 dark:text-amber-200"
        : "border-admin-border bg-background/60 text-muted-foreground";
  const Icon = tone === "info" ? Info : AlertTriangle;
  return (
    <div className={cn("flex gap-2 rounded-md border p-3 text-xs leading-5", styles)}>
      <Icon className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
      {/* Digests and other long tokens must wrap instead of forcing overflow. */}
      <div className="min-w-0 break-words">
        <p className="font-semibold">{title}</p>
        {children ? <div className="mt-1 space-y-1">{children}</div> : null}
      </div>
    </div>
  );
}

function unitGroupKey(unit: OutputRow["unit"]): string {
  return `${unit.kind}:${unit.label}`;
}

function OutputTable({
  heading,
  rows,
  summary,
}: {
  heading: string;
  rows: OutputRow[];
  summary: string;
}) {
  // Bars only compare values that share a unit; a ratio must never be scaled
  // against a money total.
  const valuesByUnit = new Map<string, OutputRow["value"][]>();
  for (const row of rows) {
    const key = unitGroupKey(row.unit);
    valuesByUnit.set(key, [...(valuesByUnit.get(key) ?? []), row.value]);
  }
  return (
    <div className="space-y-2">
      <h3 className="text-sm font-semibold text-foreground">{heading}</h3>
      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-sm">
          <caption className="mb-2 text-left text-xs text-muted-foreground">{summary}</caption>
          <thead>
            <tr className="border-b border-admin-border text-left text-xs uppercase tracking-wide text-muted-foreground">
              <th scope="col" className="py-2 pr-3 font-medium">
                Metric
              </th>
              <th scope="col" className="py-2 pr-3 text-right font-medium">
                Value
              </th>
              <th scope="col" className="py-2 pr-3 font-medium">
                Relative size
              </th>
              <th scope="col" className="py-2 font-medium">
                How it was derived
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => {
              const percent = barPercent(row.value, valuesByUnit.get(unitGroupKey(row.unit)) ?? []);
              return (
                <tr key={row.metric} className="border-b border-admin-border/60 align-top">
                  <th scope="row" className="py-2 pr-3 text-left font-medium text-foreground">
                    {row.metricLabel}
                  </th>
                  <td className="py-2 pr-3 text-right">
                    <ValueCell value={row.value} unit={row.unit} />
                  </td>
                  <td className="py-2 pr-3">
                    {percent === null ? (
                      <span className="text-xs text-muted-foreground">
                        {row.value.kind === "unknown"
                          ? "no bar — the value is unknown"
                          : "no bar — no positive same-unit scale"}
                      </span>
                    ) : (
                      <span
                        aria-hidden="true"
                        className="block h-2 w-24 overflow-hidden rounded-full bg-foreground/10"
                      >
                        <span
                          className="block h-full rounded-full bg-primary/70"
                          style={{ width: `${percent}%` }}
                        />
                      </span>
                    )}
                  </td>
                  <td className="py-2 text-xs leading-5 text-muted-foreground">{row.explanation}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </div>
  );
}

function ComparisonTable({ rows }: { rows: ComparisonRow[] }) {
  return (
    <div className="overflow-x-auto">
      <table className="w-full border-collapse text-sm">
        <caption className="mb-2 text-left text-xs text-muted-foreground">
          Both runs use the same formula version, contract version, currency, and workflow version.
          Values are copied from each run&apos;s receipt; no delta is computed.
        </caption>
        <thead>
          <tr className="border-b border-admin-border text-left text-xs uppercase tracking-wide text-muted-foreground">
            <th scope="col" className="py-2 pr-3 font-medium">
              Metric
            </th>
            <th scope="col" className="py-2 pr-3 text-right font-medium">
              Baseline run
            </th>
            <th scope="col" className="py-2 pr-3 text-right font-medium">
              Selected run
            </th>
            <th scope="col" className="py-2 font-medium">
              Direction
            </th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row.metric} className="border-b border-admin-border/60">
              <th scope="row" className="py-2 pr-3 text-left font-medium text-foreground">
                {row.metricLabel}
              </th>
              <td className="py-2 pr-3 text-right">
                <ValueCell value={row.left} unit={row.unit} />
              </td>
              <td className="py-2 pr-3 text-right">
                <ValueCell value={row.right} unit={row.unit} />
              </td>
              <td
                className={cn(
                  "py-2 text-xs",
                  row.relation === "indeterminate" ? "text-destructive" : "text-muted-foreground",
                )}
              >
                {row.relationLabel}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

const NO_BASELINES: { id: string; label: string; proof: JsonValue }[] = [];
const NO_TASKS: unknown[] = [];

export function WorkflowEconomicsReport({
  proof,
  comparableProofs = NO_BASELINES,
  nowIso = null,
  tasksCreated = NO_TASKS,
  tasksAnchorId,
}: {
  proof: JsonValue;
  /** Earlier runs of the same scenario, newest first, used as comparison baselines. */
  comparableProofs?: { id: string; label: string; proof: JsonValue }[];
  /** Reference time for wall-clock report age. Omit during SSR to stay hydration-safe. */
  nowIso?: string | null;
  tasksCreated?: unknown[];
  /** DOM id of the page's "Tasks created" panel, for the drill-down link. */
  tasksAnchorId?: string;
}) {
  const headingId = useId();
  const report = useMemo(() => readEconomicsReport(proof), [proof]);
  const baselines = useMemo(
    () =>
      comparableProofs
        .map((entry) => ({ ...entry, report: readEconomicsReport(entry.proof) }))
        .filter((entry): entry is typeof entry & { report: EconomicsReportView } => !!entry.report),
    [comparableProofs],
  );
  const [baselineId, setBaselineId] = useState<string>("");
  const baseline = baselines.find((entry) => entry.id === baselineId) ?? null;
  const comparison = useMemo(
    () => (report && baseline ? compareEconomicsReports(baseline.report, report) : null),
    [report, baseline],
  );

  if (!report) return null;

  const age = reportAgeSeconds(report, nowIso);

  return (
    <section aria-labelledby={headingId} className="space-y-5">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2 id={headingId} className="text-base font-semibold text-foreground">
            Workflow economics
          </h2>
          <p className="mt-1 text-xs leading-5 text-muted-foreground">
            Deterministic calculator output for workflow{" "}
            <span className="font-mono">{report.workflowKey}</span> v
            <span className="font-mono">{report.workflowVersion}</span>, reported in{" "}
            {report.reportingCurrency}. Advisory analytics only — this report cannot approve or
            dispatch work.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Badge
            variant="outline"
            className={cn(
              "font-medium",
              report.status === "completed"
                ? "border-emerald-500/40 text-emerald-700 dark:text-emerald-300"
                : "border-destructive/50 text-destructive",
            )}
          >
            {report.statusLabel}
          </Badge>
          <Badge
            variant="outline"
            className={cn(
              "font-medium",
              report.partial ? "border-amber-500/50 text-amber-700 dark:text-amber-300" : "",
            )}
          >
            {report.completenessLabel}
          </Badge>
        </div>
      </div>

      {report.partial ? (
        <Notice tone="warning" title="This report is not a complete picture.">
          <p>{report.completenessLabel}.</p>
          {report.missingMetricLabels.length ? (
            <p>
              Unknown inputs: {report.missingMetricLabels.join(", ")}. These were never coerced to
              zero, so dependent outputs stay unknown.
            </p>
          ) : null}
          {report.assumptionMetricLabels.length ? (
            <p>Assumption-backed inputs: {report.assumptionMetricLabels.join(", ")}.</p>
          ) : null}
        </Notice>
      ) : null}

      {report.refusals.length ? (
        <Notice tone="danger" title="The deterministic boundary refused this calculation.">
          <ul className="list-disc space-y-1 pl-4">
            {report.refusals.map((refusal, index) => (
              <li key={`${refusal.code}-${index}`}>{refusal.detail}</li>
            ))}
          </ul>
        </Notice>
      ) : null}

      {report.outputs.length ? (
        <OutputTable
          heading="Base economics"
          rows={report.outputs}
          summary="Every value is copied verbatim from the calculator receipt. Bars are decorative and scaled only against same-unit values in this table."
        />
      ) : (
        <Notice tone="info" title="No calculator outputs were produced.">
          <p>Missing inputs and refusals above remain authoritative.</p>
        </Notice>
      )}

      {report.breakEven.length ? (
        <OutputTable
          heading="Break-even and payback"
          rows={report.breakEven}
          summary="Break-even points and payback are reported separately so they are not read as another cost line."
        />
      ) : null}

      {report.bands.length ? (
        <div className="space-y-2">
          <h3 className="text-sm font-semibold text-foreground">Sensitivity bands</h3>
          {report.sensitivityPartial && report.sensitivityTermination ? (
            <Notice tone="warning" title={report.sensitivityTermination.label}>
              <p>{report.sensitivityTermination.detail}</p>
            </Notice>
          ) : null}
          <div className="overflow-x-auto">
            <table className="w-full border-collapse text-sm">
              <caption className="mb-2 text-left text-xs text-muted-foreground">
                One row per evaluated grid cell. A cell&apos;s value belongs to its whole
                coordinate combination — in a two-way grid it must not be read against a single
                axis — and comes from that cell&apos;s own receipt; nothing between cells is
                interpolated.
              </caption>
              <thead>
                <tr className="border-b border-admin-border text-left text-xs uppercase tracking-wide text-muted-foreground">
                  <th scope="col" className="py-2 pr-3 font-medium">
                    Grid cell
                  </th>
                  <th scope="col" className="py-2 pr-3 text-right font-medium">
                    Contribution per workflow
                  </th>
                  <th scope="col" className="py-2 pr-3 font-medium">
                    Evidence
                  </th>
                  <th scope="col" className="py-2 font-medium">
                    Failures
                  </th>
                </tr>
              </thead>
              <tbody>
                {report.bands.map((band) => (
                  <tr key={band.cellKey} className="border-b border-admin-border/60 align-top">
                    <th scope="row" className="py-2 pr-3 text-left font-normal">
                      <ul className="space-y-0.5">
                        {band.coordinates.map((coordinate) => (
                          <li key={`${coordinate.axisKey}-${coordinate.pointKey}`}>
                            <span className="font-medium text-foreground">
                              {coordinate.bandLabel}
                            </span>{" "}
                            <span className="text-xs text-muted-foreground">
                              {coordinate.dimension} ={" "}
                              <span className="font-mono tabular-nums">
                                {coordinate.axisValue} {coordinate.unit.label}
                              </span>
                            </span>
                            {coordinate.discontinuous ? (
                              <span className="block text-[11px] text-amber-700 dark:text-amber-300">
                                discontinuous from the previous point on this axis
                              </span>
                            ) : null}
                          </li>
                        ))}
                      </ul>
                    </th>
                    <td className="py-2 pr-3 text-right">
                      {band.focusValue && band.focusUnit ? (
                        <ValueCell value={band.focusValue} unit={band.focusUnit} />
                      ) : (
                        <span className="text-xs text-muted-foreground">not in this receipt</span>
                      )}
                    </td>
                    <td className="py-2 pr-3 text-xs text-muted-foreground">
                      {band.completenessLabel}
                    </td>
                    <td className="py-2 text-xs">
                      {band.failureLabels.length ? (
                        <span className="text-destructive">{band.failureLabels.join("; ")}</span>
                      ) : (
                        <span className="text-muted-foreground">none</span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      ) : null}

      {report.thresholds.length ? (
        <div className="space-y-2">
          <h3 className="text-sm font-semibold text-foreground">Failure thresholds</h3>
          <div className="overflow-x-auto">
            <table className="w-full border-collapse text-sm">
              <caption className="mb-2 text-left text-xs text-muted-foreground">
                Where each failure policy starts to bite. Non-monotonic, always-failing, and
                incomplete axes are named instead of being shown as a single crossing point.
              </caption>
              <thead>
                <tr className="border-b border-admin-border text-left text-xs uppercase tracking-wide text-muted-foreground">
                  <th scope="col" className="py-2 pr-3 font-medium">
                    Failure
                  </th>
                  <th scope="col" className="py-2 pr-3 font-medium">
                    Axis
                  </th>
                  <th scope="col" className="py-2 font-medium">
                    Verdict
                  </th>
                </tr>
              </thead>
              <tbody>
                {report.thresholds.map((threshold, index) => (
                  <tr
                    key={`${threshold.axisKey}-${threshold.failure}-${index}`}
                    className="border-b border-admin-border/60"
                  >
                    <th scope="row" className="py-2 pr-3 text-left font-medium text-foreground">
                      {threshold.failureLabel}
                    </th>
                    <td className="py-2 pr-3 text-xs text-muted-foreground">
                      {threshold.dimension}
                    </td>
                    <td className="py-2 text-xs text-muted-foreground">
                      {threshold.statusLabel}
                      {threshold.detail ? ` ${threshold.detail}` : ""}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      ) : null}

      <div className="space-y-2">
        <h3 className="text-sm font-semibold text-foreground">Evidence and freshness</h3>
        <div className="overflow-x-auto">
          <table className="w-full border-collapse text-sm">
            <caption className="mb-2 text-left text-xs text-muted-foreground">
              Freshness is the lag between each input&apos;s observation time and the moment this
              run was calculated, so it does not drift as the page is re-read.
            </caption>
            <thead>
              <tr className="border-b border-admin-border text-left text-xs uppercase tracking-wide text-muted-foreground">
                <th scope="col" className="py-2 pr-3 font-medium">
                  Input
                </th>
                <th scope="col" className="py-2 pr-3 text-right font-medium">
                  Value
                </th>
                <th scope="col" className="py-2 pr-3 font-medium">
                  Evidence state
                </th>
                <th scope="col" className="py-2 pr-3 font-medium">
                  Source
                </th>
                <th scope="col" className="py-2 text-right font-medium">
                  Age at calculation
                </th>
              </tr>
            </thead>
            <tbody>
              {report.inputs.map((input) => (
                <tr key={input.metric} className="border-b border-admin-border/60 align-top">
                  <th scope="row" className="py-2 pr-3 text-left font-medium text-foreground">
                    {input.metricLabel}
                  </th>
                  <td className="py-2 pr-3 text-right">
                    <ValueCell value={input.value} unit={input.unit} />
                  </td>
                  <td className="py-2 pr-3">
                    <EvidenceStateChip state={input.state} label={input.stateLabel} />
                  </td>
                  <td className="py-2 pr-3 text-xs text-muted-foreground">
                    <span className="font-mono">{input.sourceType}</span>
                    <span className="mt-0.5 block font-mono">{input.sourceId}</span>
                  </td>
                  <td className="py-2 text-right text-xs tabular-nums text-muted-foreground">
                    {formatDuration(input.lagSecondsAtCalculation)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        <p className="text-xs text-muted-foreground">
          Oldest cited source at calculation time:{" "}
          {formatDuration(report.stalestSourceLagSeconds)}
          {age === null
            ? ". Report age is measured after the page loads."
            : `. This report was calculated ${formatDuration(age)} ago.`}
        </p>
      </div>

      {baselines.length ? (
        <div className="space-y-2">
          <h3 className="flex items-center gap-2 text-sm font-semibold text-foreground">
            <GitCompare className="size-4 text-muted-foreground" aria-hidden="true" />
            Compare with an earlier run
          </h3>
          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor={`${headingId}-baseline`} className="text-xs text-muted-foreground">
              Baseline run
            </label>
            <select
              id={`${headingId}-baseline`}
              value={baseline ? baselineId : ""}
              onChange={(event) => setBaselineId(event.target.value)}
              className="rounded-md border border-admin-border bg-background/70 px-2 py-1 text-sm"
            >
              <option value="">None selected</option>
              {baselines.map((entry) => (
                <option key={entry.id} value={entry.id}>
                  {entry.label}
                </option>
              ))}
            </select>
          </div>
          {comparison === null ? (
            <p className="text-xs text-muted-foreground">
              Choose a baseline run to compare. Only runs produced under the same formula version,
              contract version, currency, and workflow version can be compared.
            </p>
          ) : comparison.comparable ? (
            <div className="space-y-2">
              {comparison.caveats.length ? (
                <Notice tone="warning" title="These runs differ in ways that affect the comparison.">
                  <ul className="list-disc space-y-1 pl-4">
                    {comparison.caveats.map((caveat) => (
                      <li key={caveat.field}>
                        <span className="font-medium">{caveat.field}:</span> {caveat.reason} (
                        {caveat.left} vs {caveat.right})
                      </li>
                    ))}
                  </ul>
                </Notice>
              ) : null}
              <ComparisonTable rows={comparison.rows} />
            </div>
          ) : (
            <Notice tone="danger" title="These runs cannot be compared.">
              <ul className="list-disc space-y-1 pl-4">
                {comparison.blockers.map((blocker) => (
                  <li key={blocker.field}>
                    <span className="font-medium">{blocker.field}:</span> {blocker.reason} (
                    {blocker.left} vs {blocker.right})
                  </li>
                ))}
              </ul>
            </Notice>
          )}
        </div>
      ) : null}

      <details className="rounded-lg border border-admin-border bg-background/55 p-3">
        <summary className="flex cursor-pointer items-center gap-2 text-sm font-medium text-foreground">
          <ListTree className="size-4 text-muted-foreground" aria-hidden="true" />
          Source lineage and integrity
        </summary>
        <div className="mt-3 space-y-3">
          <dl className="grid gap-2 text-xs sm:grid-cols-2">
            {[
              ["Method", report.method],
              ["Formula version", report.formulaVersion],
              ["Contract version", report.contractVersion],
              ["Scenario key", report.scenarioKey],
              ["Evidence snapshot", report.evidenceSnapshotDigest],
              ["Calculator input digest", report.calculatorInputDigest ?? "not produced"],
              ["Calculator output digest", report.calculatorOutputDigest ?? "not produced"],
              ["Sensitivity output digest", report.sensitivityOutputDigest ?? "not produced"],
              ["Report digest", report.reportDigest],
              ["Observed through", report.observationAsOf ?? "unknown"],
              ["Calculated at", report.calculatedAt ?? "unknown"],
            ].map(([label, value]) => (
              <div key={label}>
                <dt className="text-muted-foreground">{label}</dt>
                <dd className="break-all font-mono text-foreground">{value}</dd>
              </div>
            ))}
          </dl>
          {report.citations.length ? (
            <div className="overflow-x-auto">
              <table className="w-full border-collapse text-xs">
                <caption className="mb-2 text-left text-muted-foreground">
                  Cited sources behind this report.
                </caption>
                <thead>
                  <tr className="border-b border-admin-border text-left uppercase tracking-wide text-muted-foreground">
                    <th scope="col" className="py-1.5 pr-3 font-medium">
                      Source
                    </th>
                    <th scope="col" className="py-1.5 pr-3 font-medium">
                      Digest
                    </th>
                    <th scope="col" className="py-1.5 text-right font-medium">
                      Age at calculation
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {report.citations.map((citation, index) => (
                    <tr
                      key={`${citation.sourceId}-${index}`}
                      className="border-b border-admin-border/60"
                    >
                      <th scope="row" className="py-1.5 pr-3 text-left font-normal">
                        <span className="font-mono">{citation.sourceType}</span>{" "}
                        <span className="font-mono text-muted-foreground">{citation.sourceId}</span>
                      </th>
                      <td className="break-all py-1.5 pr-3 font-mono text-muted-foreground">
                        {citation.digest ?? "no digest recorded"}
                      </td>
                      <td className="py-1.5 text-right tabular-nums text-muted-foreground">
                        {formatDuration(citation.lagSecondsAtCalculation)}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : (
            <p className="text-xs text-muted-foreground">No citations were recorded.</p>
          )}
          <p className="text-xs text-muted-foreground">
            {tasksCreated.length ? (
              <>
                {tasksCreated.length} follow-up task{tasksCreated.length === 1 ? "" : "s"} were
                recorded from this report
                {tasksAnchorId ? (
                  <>
                    {" — "}
                    <a href={`#${tasksAnchorId}`} className="font-medium text-primary hover:underline">
                      open the Tasks created panel
                    </a>
                  </>
                ) : (
                  "; they are listed in the Tasks created panel"
                )}
                .
              </>
            ) : (
              "No follow-up tasks were created from this report."
            )}
          </p>
        </div>
      </details>
    </section>
  );
}
