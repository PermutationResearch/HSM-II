"use client";

// Per-company eval results dashboard (Productization Phase 2c).
//
// Reads company_eval_runs via GET /api/company/companies/:id/eval-runs.
// Surfaces the latest verdict, the trend, and — per the session's governance
// rule — a scorer-version drift warning (scores produced by different
// instrument versions are not directly comparable).

import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Loader2,
  RefreshCw,
  AlertTriangle,
  ShieldAlert,
  Plus,
  Trash2,
} from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { cn } from "@/app/lib/utils";
import { readKnownValue } from "@/app/lib/known-value";

type Run = {
  id: string;
  candidate: string;
  scorer_version: string | null;
  n_tasks: number;
  mean_score: number | null;
  finalize_rate: number | null;
  error_rate: number | null;
  pass_threshold: number;
  passed: boolean;
  finished_at: string;
  dataset_content_hash: string | null;
};

type KillCriterion = {
  id: string;
  label: string;
  description: string | null;
  metric: string;
  comparator: string;
  threshold: number;
  window_n: number;
  scorer_version: string | null;
  action: string | null;
  enabled: boolean;
  firing: boolean;
  last_fired_at: string | null;
};

const CMP_LABEL = {
  lt: "<",
  lte: "≤",
  gt: ">",
  gte: "≥",
} satisfies Record<string, string>;

function fmt(n: number | null, digits = 3): string {
  return n === null || n === undefined ? "—" : n.toFixed(digits);
}

function scoreColor(mean: number | null, threshold: number): string {
  if (mean === null) return "text-zinc-500";
  if (mean >= threshold) return "text-emerald-400";
  if (mean >= threshold * 0.6) return "text-amber-400";
  return "text-red-400";
}

export default function EvalRunsDashboard() {
  const { apiBase, companyId } = useWorkspace();
  const [runs, setRuns] = useState<Run[]>([]);
  const [criteria, setCriteria] = useState<KillCriterion[]>([]);
  const [reviewStats, setReviewStats] = useState<{
    reviewed: number;
    override: number;
    override_rate: number | null;
  } | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // Kill-criterion add form
  const [kcLabel, setKcLabel] = useState("");
  const [kcMetric, setKcMetric] = useState("mean_score");
  const [kcCmp, setKcCmp] = useState("lt");
  const [kcThreshold, setKcThreshold] = useState("0.4");
  const [kcWindow, setKcWindow] = useState("3");
  const [kcScorer, setKcScorer] = useState("");
  const [kcAction, setKcAction] = useState("");

  const load = useCallback(async () => {
    if (!companyId) return;
    setLoading(true);
    setError(null);
    try {
      const [runRes, kcRes, rvRes] = await Promise.all([
        fetch(`${apiBase}/api/company/companies/${companyId}/eval-runs`),
        fetch(`${apiBase}/api/company/companies/${companyId}/kill-criteria`),
        fetch(`${apiBase}/api/company/companies/${companyId}/eval-reviews?status=all`),
      ]);
      if (!runRes.ok) throw new Error(`eval-runs ${runRes.status}`);
      if (!kcRes.ok) throw new Error(`kill-criteria ${kcRes.status}`);
      setRuns((await runRes.json()).runs ?? []);
      setCriteria((await kcRes.json()).criteria ?? []);
      if (rvRes.ok) {
        setReviewStats((await rvRes.json()).stats ?? null);
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, [apiBase, companyId]);

  const evaluateNow = useCallback(async () => {
    if (!companyId) return;
    setBusy(true);
    try {
      await fetch(
        `${apiBase}/api/company/companies/${companyId}/kill-criteria/evaluate`,
        { method: "POST" },
      );
      await load();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }, [apiBase, companyId, load]);

  async function addCriterion() {
    if (!companyId) return;
    setBusy(true);
    setError(null);
    try {
      const res = await fetch(
        `${apiBase}/api/company/companies/${companyId}/kill-criteria`,
        {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            label: kcLabel.trim(),
            metric: kcMetric,
            comparator: kcCmp,
            threshold: Number.parseFloat(kcThreshold),
            window_n: Number.parseInt(kcWindow, 10) || 1,
            scorer_version: kcScorer.trim() || null,
            action: kcAction.trim() || null,
          }),
        },
      );
      if (!res.ok) {
        const b = await res.json().catch(() => ({}));
        throw new Error(
          b.error ? `${b.error}${b.hint ? ` — ${b.hint}` : ""}` : `HTTP ${res.status}`,
        );
      }
      setKcLabel("");
      setKcAction("");
      await load();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function disableCriterion(label: string) {
    if (!companyId) return;
    setBusy(true);
    try {
      await fetch(
        `${apiBase}/api/company/companies/${companyId}/kill-criteria/${encodeURIComponent(label)}`,
        { method: "DELETE" },
      );
      await load();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    load();
  }, [load]);

  const latest = runs[0] ?? null;

  // Governance: flag when the history mixes scorer versions — those scores
  // were produced by different instruments and are not directly comparable.
  const scorerVersions = useMemo(
    () =>
      Array.from(
        new Set(
          runs
            .map((r) => r.scorer_version)
            .filter((version): version is string => Boolean(version)),
        ),
      ),
    [runs],
  );
  const maxMean = useMemo(
    () => Math.max(0.0001, ...runs.map((r) => r.mean_score ?? 0)),
    [runs],
  );
  const firingCriteria = useMemo(
    () => criteria.filter((c) => c.enabled && c.firing),
    [criteria],
  );

  if (!companyId) {
    return (
      <div className="p-6 text-sm text-zinc-400">
        Select a company to view its eval results.
      </div>
    );
  }

  return (
    <div className="mx-auto max-w-5xl space-y-8 p-6">
      <header className="flex items-start justify-between">
        <div className="space-y-1">
          <h1 className="text-xl font-semibold text-zinc-100">Eval Results</h1>
          <p className="text-sm text-zinc-400">
            Scheduled eval history for this company. Every score is stamped with
            the harness version that produced it.
          </p>
        </div>
        <Button variant="outline" size="sm" onClick={load} disabled={loading}>
          {loading ? (
            <Loader2 className="h-4 w-4 animate-spin" />
          ) : (
            <RefreshCw className="h-4 w-4" />
          )}
          Refresh
        </Button>
      </header>

      {error && (
        <div className="rounded-md border border-red-500/30 bg-red-500/10 px-4 py-2 text-sm text-red-300">
          {error}
        </div>
      )}

      {scorerVersions.length > 1 && (
        <div className="flex items-start gap-2 rounded-md border border-amber-500/30 bg-amber-500/10 px-4 py-2 text-sm text-amber-300">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          <span>
            History mixes {scorerVersions.length} scorer versions (
            {scorerVersions.join(", ")}). Scores across versions are not
            directly comparable — compare within a single scorer_version.
          </span>
        </div>
      )}

      {reviewStats &&
        reviewStats.reviewed > 0 &&
        reviewStats.override_rate !== null && (
          <div
            className={cn(
              "flex items-center gap-2 rounded-md border px-4 py-2 text-sm",
              reviewStats.override_rate >= 0.2
                ? "border-red-500/40 bg-red-500/10 text-red-300"
                : "border-zinc-800 bg-zinc-900/40 text-zinc-400",
            )}
          >
            <AlertTriangle className="h-4 w-4 shrink-0" />
            <span>
              Human override rate{" "}
              <span className="font-semibold tabular-nums">
                {Math.round(reviewStats.override_rate * 100)}%
              </span>{" "}
              ({reviewStats.override} of {reviewStats.reviewed} reviewed).{" "}
              {reviewStats.override_rate >= 0.2
                ? "The automated scores are suspect — reviewers frequently disagree with the scorer."
                : "Reviewers corroborate the automated scorer."}
            </span>
          </div>
        )}

      {firingCriteria.length > 0 && (
        <div className="space-y-1 rounded-md border border-red-500/40 bg-red-500/10 px-4 py-3 text-sm text-red-300">
          <div className="flex items-center gap-2 font-medium">
            <ShieldAlert className="h-4 w-4 shrink-0" />
            {firingCriteria.length} kill-criterion(s) FIRING — a promoted change
            is suspect. Human review required (no auto-revert).
          </div>
          <ul className="ml-6 list-disc text-red-200/90">
            {firingCriteria.map((c) => (
              <li key={c.id}>
                <span className="font-mono">{c.label}</span>: {c.metric}{" "}
                {readKnownValue(CMP_LABEL, c.comparator) ?? c.comparator} {c.threshold} over last{" "}
                {c.window_n}
                {c.scorer_version ? ` @${c.scorer_version}` : ""}
                {c.action ? ` → ${c.action}` : ""}
              </li>
            ))}
          </ul>
        </div>
      )}

      {!loading && runs.length === 0 && (
        <div className="rounded-lg border border-zinc-800 p-8 text-center text-sm text-zinc-500">
          No runs yet. Configure tasks on the Eval Pack page, then schedule or
          run an eval.
        </div>
      )}

      {latest && (
        <section className="grid grid-cols-4 gap-4">
          <div className="rounded-lg border border-zinc-800 p-4">
            <div className="text-xs uppercase text-zinc-500">Latest mean</div>
            <div
              className={cn(
                "mt-1 text-3xl font-semibold tabular-nums",
                scoreColor(latest.mean_score, latest.pass_threshold),
              )}
            >
              {fmt(latest.mean_score)}
            </div>
            <div className="mt-1 text-xs text-zinc-500">
              threshold {fmt(latest.pass_threshold, 2)}
            </div>
          </div>
          <div className="rounded-lg border border-zinc-800 p-4">
            <div className="text-xs uppercase text-zinc-500">Verdict</div>
            <div
              className={cn(
                "mt-1 text-2xl font-semibold",
                latest.passed ? "text-emerald-400" : "text-red-400",
              )}
            >
              {latest.passed ? "PASS" : "FAIL"}
            </div>
            <div className="mt-1 text-xs text-zinc-500">
              {latest.n_tasks} task(s)
            </div>
          </div>
          <div className="rounded-lg border border-zinc-800 p-4">
            <div className="text-xs uppercase text-zinc-500">Finalize / err</div>
            <div className="mt-1 text-2xl font-semibold text-zinc-200 tabular-nums">
              {fmt(latest.finalize_rate, 2)}
            </div>
            <div className="mt-1 text-xs text-zinc-500">
              error {fmt(latest.error_rate, 2)}
            </div>
          </div>
          <div className="rounded-lg border border-zinc-800 p-4">
            <div className="text-xs uppercase text-zinc-500">Scorer</div>
            <div className="mt-1 font-mono text-lg text-zinc-200">
              {latest.scorer_version ?? "—"}
            </div>
            <div className="mt-1 text-xs text-zinc-500">
              {latest.finished_at?.slice(0, 19).replace("T", " ")}
            </div>
          </div>
        </section>
      )}

      {runs.length > 0 && (
        <section className="space-y-3">
          <h2 className="text-sm font-medium text-zinc-300">
            History ({runs.length})
          </h2>
          <div className="overflow-hidden rounded-lg border border-zinc-800">
            <table className="w-full text-sm">
              <thead className="bg-zinc-900/60 text-left text-xs uppercase text-zinc-500">
                <tr>
                  <th className="px-3 py-2">Finished</th>
                  <th className="px-3 py-2">Candidate</th>
                  <th className="px-3 py-2">Scorer</th>
                  <th className="px-3 py-2">Dataset</th>
                  <th className="px-3 py-2">Tasks</th>
                  <th className="px-3 py-2">Mean</th>
                  <th className="px-3 py-2 w-1/3">Trend</th>
                  <th className="px-3 py-2">Verdict</th>
                </tr>
              </thead>
              <tbody>
                {runs.map((r) => (
                  <tr key={r.id} className="border-t border-zinc-800">
                    <td className="px-3 py-2 text-zinc-400">
                      {r.finished_at?.slice(0, 19).replace("T", " ")}
                    </td>
                    <td className="px-3 py-2 font-mono text-zinc-300">
                      {r.candidate}
                    </td>
                    <td className="px-3 py-2 font-mono text-zinc-400">
                      {r.scorer_version ?? "—"}
                    </td>
                    <td
                      className="px-3 py-2 font-mono text-zinc-400"
                      title={r.dataset_content_hash ?? undefined}
                    >
                      {r.dataset_content_hash?.slice(0, 8) ?? "—"}
                    </td>
                    <td className="px-3 py-2 text-zinc-400">{r.n_tasks}</td>
                    <td
                      className={cn(
                        "px-3 py-2 tabular-nums font-medium",
                        scoreColor(r.mean_score, r.pass_threshold),
                      )}
                    >
                      {fmt(r.mean_score)}
                    </td>
                    <td className="px-3 py-2">
                      <div className="h-2 w-full rounded bg-zinc-800">
                        <div
                          className={cn(
                            "h-2 rounded",
                            r.passed ? "bg-emerald-500/70" : "bg-red-500/60",
                          )}
                          style={{
                            width: `${Math.min(100, ((r.mean_score ?? 0) / maxMean) * 100)}%`,
                          }}
                        />
                      </div>
                    </td>
                    <td className="px-3 py-2">
                      <span
                        className={cn(
                          "rounded px-2 py-0.5 text-xs",
                          r.passed
                            ? "bg-emerald-500/15 text-emerald-400"
                            : "bg-red-500/15 text-red-400",
                        )}
                      >
                        {r.passed ? "PASS" : "FAIL"}
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>
      )}

      {/* Governance: kill-criteria */}
      <section className="space-y-3">
        <div className="flex items-center justify-between">
          <h2 className="text-sm font-medium text-zinc-300">
            Kill-criteria ({criteria.filter((c) => c.enabled).length} active)
          </h2>
          <Button
            variant="outline"
            size="sm"
            onClick={evaluateNow}
            disabled={busy}
          >
            {busy ? (
              <Loader2 className="h-4 w-4 animate-spin" />
            ) : (
              <ShieldAlert className="h-4 w-4" />
            )}
            Re-evaluate
          </Button>
        </div>
        <p className="text-xs text-zinc-500">
          Pre-registered falsifiable conditions. A criterion fires when the last
          N runs (optionally one scorer version) all breach — the dashboard
          flags it; nothing auto-reverts.
        </p>

        <div className="overflow-hidden rounded-lg border border-zinc-800">
          <table className="w-full text-sm">
            <thead className="bg-zinc-900/60 text-left text-xs uppercase text-zinc-500">
              <tr>
                <th className="px-3 py-2">Label</th>
                <th className="px-3 py-2">Condition</th>
                <th className="px-3 py-2">Scope</th>
                <th className="px-3 py-2">State</th>
                <th className="px-3 py-2" />
              </tr>
            </thead>
            <tbody>
              {criteria.filter((c) => c.enabled).length === 0 && (
                <tr>
                  <td colSpan={5} className="px-3 py-6 text-center text-zinc-500">
                    No kill-criteria. Add one to govern this company&apos;s runs.
                  </td>
                </tr>
              )}
              {criteria
                .filter((c) => c.enabled)
                .map((c) => (
                  <tr key={c.id} className="border-t border-zinc-800">
                    <td className="px-3 py-2 font-mono text-zinc-200">
                      {c.label}
                    </td>
                    <td className="px-3 py-2 text-zinc-300">
                      {c.metric} {readKnownValue(CMP_LABEL, c.comparator) ?? c.comparator}{" "}
                      {c.threshold} · last {c.window_n}
                    </td>
                    <td className="px-3 py-2 text-zinc-400">
                      {c.scorer_version ?? "any scorer"}
                    </td>
                    <td className="px-3 py-2">
                      {c.firing ? (
                        <span className="rounded bg-red-500/15 px-2 py-0.5 text-xs text-red-400">
                          FIRING
                        </span>
                      ) : (
                        <span className="text-zinc-500">ok</span>
                      )}
                    </td>
                    <td className="px-3 py-2 text-right">
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => disableCriterion(c.label)}
                        disabled={busy}
                      >
                        <Trash2 className="h-4 w-4 text-red-400" />
                      </Button>
                    </td>
                  </tr>
                ))}
            </tbody>
          </table>
        </div>

        <div className="grid grid-cols-6 gap-2 rounded-lg border border-zinc-800 p-3 text-xs">
          <input
            className="rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-zinc-100"
            placeholder="label"
            value={kcLabel}
            onChange={(e) => setKcLabel(e.target.value)}
          />
          <select
            className="rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-zinc-100"
            value={kcMetric}
            onChange={(e) => setKcMetric(e.target.value)}
          >
            <option value="mean_score">mean_score</option>
            <option value="finalize_rate">finalize_rate</option>
            <option value="error_rate">error_rate</option>
          </select>
          <select
            className="rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-zinc-100"
            value={kcCmp}
            onChange={(e) => setKcCmp(e.target.value)}
          >
            <option value="lt">&lt;</option>
            <option value="lte">≤</option>
            <option value="gt">&gt;</option>
            <option value="gte">≥</option>
          </select>
          <input
            className="rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-zinc-100"
            placeholder="threshold"
            value={kcThreshold}
            onChange={(e) => setKcThreshold(e.target.value)}
          />
          <input
            className="rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-zinc-100"
            placeholder="window N"
            value={kcWindow}
            onChange={(e) => setKcWindow(e.target.value)}
          />
          <Button
            size="sm"
            onClick={addCriterion}
            disabled={busy || !kcLabel.trim()}
          >
            <Plus className="h-4 w-4" />
            Add
          </Button>
          <input
            className="col-span-3 rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-zinc-100"
            placeholder="scorer_version (optional — recommended; never compare across versions)"
            value={kcScorer}
            onChange={(e) => setKcScorer(e.target.value)}
          />
          <input
            className="col-span-3 rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-zinc-100"
            placeholder="action on fire (e.g. revert Gate 3)"
            value={kcAction}
            onChange={(e) => setKcAction(e.target.value)}
          />
        </div>
      </section>
    </div>
  );
}
