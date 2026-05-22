"use client";

// Human-review queue (Productization Phase 3, step 3).
//
// The automated scorer can be confidently wrong (proven this session:
// task_state read 0.25 for months, 100% artifact). A reviewer AGREES with or
// OVERRIDES the automated verdict on a sampled subset. The override rate is
// the per-company convincing-vs-correct signal — surfaced here and on the
// results dashboard. An override MUST state the correct verdict.

import { useCallback, useEffect, useState } from "react";
import { Loader2, RefreshCw, Check, X } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { cn } from "@/app/lib/utils";

type Review = {
  id: string;
  candidate: string;
  task_label: string;
  scorer: string;
  scorer_version: string | null;
  prompt: string | null;
  agent_answer: string | null;
  auto_score: number | null;
  auto_passed: boolean | null;
  status: string;
  reviewer: string | null;
  reviewer_verdict: string | null;
  note: string | null;
};

type Stats = {
  pending: number;
  agree: number;
  override: number;
  reviewed: number;
  override_rate: number | null;
};

export default function ReviewQueuePage() {
  const { apiBase, companyId } = useWorkspace();
  const [reviews, setReviews] = useState<Review[]>([]);
  const [stats, setStats] = useState<Stats | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [notes, setNotes] = useState<Record<string, string>>({});

  const load = useCallback(async () => {
    if (!companyId) return;
    setLoading(true);
    setError(null);
    try {
      const res = await fetch(
        `${apiBase}/api/company/companies/${companyId}/eval-reviews?status=pending`,
      );
      if (!res.ok) throw new Error(`eval-reviews ${res.status}`);
      const d = await res.json();
      setReviews(d.reviews ?? []);
      setStats(d.stats ?? null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, [apiBase, companyId]);

  useEffect(() => {
    load();
  }, [load]);

  async function submit(
    id: string,
    status: "agree" | "override",
    reviewer_verdict?: "pass" | "fail",
  ) {
    if (!companyId) return;
    setBusyId(id);
    setError(null);
    try {
      const res = await fetch(
        `${apiBase}/api/company/companies/${companyId}/eval-reviews/${id}`,
        {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            status,
            reviewer_verdict,
            reviewer: "console",
            note: notes[id] ?? null,
          }),
        },
      );
      if (!res.ok) {
        const b = await res.json().catch(() => ({}));
        throw new Error(b.error ?? `HTTP ${res.status}`);
      }
      await load();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusyId(null);
    }
  }

  if (!companyId) {
    return (
      <div className="p-6 text-sm text-zinc-400">
        Select a company to review its scored turns.
      </div>
    );
  }

  const rate = stats?.override_rate;
  const ratePct = rate === null || rate === undefined ? null : Math.round(rate * 100);

  return (
    <div className="mx-auto max-w-4xl space-y-6 p-6">
      <header className="flex items-start justify-between">
        <div className="space-y-1">
          <h1 className="text-xl font-semibold text-zinc-100">Review Queue</h1>
          <p className="text-sm text-zinc-400">
            Sampled scored turns. Agree with the automated verdict, or override
            it — the override rate is the check on the scorer itself.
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

      {stats && (
        <div className="grid grid-cols-4 gap-4">
          <div className="rounded-lg border border-zinc-800 p-4">
            <div className="text-xs uppercase text-zinc-500">Pending</div>
            <div className="mt-1 text-2xl font-semibold text-zinc-100">
              {stats.pending}
            </div>
          </div>
          <div className="rounded-lg border border-zinc-800 p-4">
            <div className="text-xs uppercase text-zinc-500">Reviewed</div>
            <div className="mt-1 text-2xl font-semibold text-zinc-200">
              {stats.reviewed}
            </div>
          </div>
          <div className="rounded-lg border border-zinc-800 p-4">
            <div className="text-xs uppercase text-zinc-500">Overrides</div>
            <div className="mt-1 text-2xl font-semibold text-zinc-200">
              {stats.override}
            </div>
          </div>
          <div
            className={cn(
              "rounded-lg border p-4",
              ratePct !== null && ratePct >= 20
                ? "border-red-500/40 bg-red-500/10"
                : "border-zinc-800",
            )}
          >
            <div className="text-xs uppercase text-zinc-500">
              Override rate
            </div>
            <div
              className={cn(
                "mt-1 text-2xl font-semibold tabular-nums",
                ratePct === null
                  ? "text-zinc-500"
                  : ratePct >= 20
                    ? "text-red-400"
                    : "text-emerald-400",
              )}
            >
              {ratePct === null ? "—" : `${ratePct}%`}
            </div>
            <div className="mt-1 text-xs text-zinc-500">
              {ratePct !== null && ratePct >= 20
                ? "scorer suspect"
                : "scorer corroborated"}
            </div>
          </div>
        </div>
      )}

      {!loading && reviews.length === 0 && (
        <div className="rounded-lg border border-zinc-800 p-8 text-center text-sm text-zinc-500">
          No pending reviews. Sampled turns appear here after a scheduled run.
        </div>
      )}

      <div className="space-y-4">
        {reviews.map((r) => (
          <div
            key={r.id}
            className="space-y-3 rounded-lg border border-zinc-800 p-4"
          >
            <div className="flex flex-wrap items-center gap-2 text-xs text-zinc-500">
              <span className="font-mono text-zinc-300">{r.task_label}</span>
              <span>· {r.scorer}</span>
              {r.scorer_version && (
                <span>· scorer {r.scorer_version}</span>
              )}
              <span>· {r.candidate}</span>
              <span className="ml-auto">
                auto:{" "}
                <span
                  className={cn(
                    "font-medium",
                    r.auto_passed ? "text-emerald-400" : "text-red-400",
                  )}
                >
                  {r.auto_score === null ? "—" : r.auto_score.toFixed(3)}{" "}
                  {r.auto_passed === null
                    ? ""
                    : r.auto_passed
                      ? "(pass)"
                      : "(fail)"}
                </span>
              </span>
            </div>

            <div>
              <div className="text-xs uppercase text-zinc-500">Task</div>
              <p className="mt-1 whitespace-pre-wrap text-sm text-zinc-300">
                {r.prompt || "—"}
              </p>
            </div>
            <div>
              <div className="text-xs uppercase text-zinc-500">
                Agent answer
              </div>
              <pre className="mt-1 max-h-56 overflow-auto whitespace-pre-wrap rounded bg-zinc-900/60 p-3 text-xs text-zinc-200">
                {r.agent_answer || "(no answer produced)"}
              </pre>
            </div>

            <input
              className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-xs text-zinc-100"
              placeholder="note (optional)"
              value={notes[r.id] ?? ""}
              onChange={(e) =>
                setNotes((s) => ({ ...s, [r.id]: e.target.value }))
              }
            />

            <div className="flex flex-wrap gap-2">
              <Button
                size="sm"
                onClick={() => submit(r.id, "agree")}
                disabled={busyId === r.id}
              >
                {busyId === r.id ? (
                  <Loader2 className="h-4 w-4 animate-spin" />
                ) : (
                  <Check className="h-4 w-4" />
                )}
                Agree with scorer
              </Button>
              <Button
                size="sm"
                variant="outline"
                onClick={() => submit(r.id, "override", "pass")}
                disabled={busyId === r.id}
              >
                <X className="h-4 w-4 text-amber-400" />
                Override → should PASS
              </Button>
              <Button
                size="sm"
                variant="outline"
                onClick={() => submit(r.id, "override", "fail")}
                disabled={busyId === r.id}
              >
                <X className="h-4 w-4 text-amber-400" />
                Override → should FAIL
              </Button>
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
