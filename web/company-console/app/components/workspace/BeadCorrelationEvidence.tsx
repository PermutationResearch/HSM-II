"use client";

// Bead ↔ task/run correlation evidence surfaces (bead hsm-bead-task-run-correlation-7mm).
//
// Two read-only projections of the append-only bead_task_correlations ledger:
// the bead side (is this bead's work proven by a completed run receipt?) and
// the run side (which bead does this run implement?). Mutations happen through
// the governed lanes, never here.

import { useQuery } from "@tanstack/react-query";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { isRecordValue } from "@/app/lib/json-value";

type Correlation = {
  id: string;
  bead_id: string;
  task_id: string;
  run_id: string | null;
  receipt_id: string | null;
  phase: string;
  outcome: string | null;
  provenance: string;
  created_by: string;
  created_at: string;
};

type CloseReadiness = {
  bead_id: string;
  linked_tasks: number;
  completed_runs: number;
  successful_runs: number;
  ready: boolean;
};

type RunCorrelationEnvelope = {
  run?: { task_id?: string | null };
  task_id?: string | null;
};

async function fetchJson<T extends object>(url: string): Promise<T> {
  const res = await fetch(url, { cache: "no-store" });
  const raw = await res.json().catch(() => ({}));
  const json = isRecordValue(raw) ? raw : {};
  if (!res.ok) throw new Error(String(json.error ?? res.statusText));
  // SAFETY: each caller supplies the endpoint-owned envelope contract and the response has been reduced to a JSON object above.
  return json as T;
}

function PhaseBadge({ correlation }: { correlation: Correlation }) {
  const completed = correlation.phase === "completed";
  const success = correlation.outcome === "success";
  return (
    <span
      className={
        "rounded px-1.5 py-0.5 text-[10px] font-medium " +
        (completed
          ? success
            ? "bg-emerald-500/15 text-emerald-600 dark:text-emerald-400"
            : "bg-amber-500/15 text-amber-600 dark:text-amber-400"
          : "bg-sky-500/15 text-sky-600 dark:text-sky-400")
      }
    >
      {completed ? `completed: ${correlation.outcome}` : "linked"}
    </span>
  );
}

/** Bead-side view: close readiness + every correlation row for the bead. */
export function BeadCorrelationPanel({ beadId }: { beadId: string }) {
  const { apiBase, companyId } = useWorkspace();
  const enabled = Boolean(companyId && beadId);

  const readiness = useQuery({
    queryKey: ["hsm", "bead-close-readiness", companyId, beadId],
    enabled,
    queryFn: () =>
      fetchJson<{ close_readiness: CloseReadiness }>(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/beads/${encodeURIComponent(beadId)}/close-readiness`),
      ),
    refetchInterval: 30_000,
  });
  const correlations = useQuery({
    queryKey: ["hsm", "bead-correlations", companyId, beadId],
    enabled,
    queryFn: () =>
      fetchJson<{ correlations: Correlation[] }>(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/beads/correlations?bead_id=${encodeURIComponent(beadId)}`),
      ),
    refetchInterval: 30_000,
  });

  if (!beadId) return null;
  if (!companyId) {
    return (
      <p className="px-3 pb-3 text-xs text-muted-foreground" data-testid="bead-correlation-no-company">
        Select a company to see task/run correlation evidence for this bead.
      </p>
    );
  }

  const ready = readiness.data?.close_readiness;
  const rows = correlations.data?.correlations ?? [];
  return (
    <div className="mx-3 mb-3 rounded-md border border-admin-border bg-background p-3" data-testid="bead-correlation-panel">
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-xs font-medium text-foreground">Company OS correlation</h3>
        {ready ? (
          <span
            className={
              "rounded px-1.5 py-0.5 text-[10px] font-medium " +
              (ready.ready
                ? "bg-emerald-500/15 text-emerald-600 dark:text-emerald-400"
                : "bg-zinc-500/15 text-muted-foreground")
            }
          >
            {ready.ready
              ? `close-ready: ${ready.successful_runs} successful run${ready.successful_runs === 1 ? "" : "s"}`
              : `not close-ready (${ready.linked_tasks} linked, ${ready.completed_runs} completed, 0 successful)`}
          </span>
        ) : null}
      </div>
      {readiness.error || correlations.error ? (
        <p className="mt-2 text-xs text-muted-foreground">
          Correlation ledger unavailable: {String(readiness.error ?? correlations.error)}
        </p>
      ) : rows.length === 0 ? (
        <p className="mt-2 text-xs text-muted-foreground">
          No Company OS task is linked to this bead yet. Link one via the correlations API to make its closure receipt-backed.
        </p>
      ) : (
        <ul className="mt-2 space-y-1">
          {rows.map((row) => (
            <li key={row.id} className="flex flex-wrap items-center gap-2 text-xs text-foreground">
              <PhaseBadge correlation={row} />
              <span className="font-mono text-[11px]">task {row.task_id.slice(0, 8)}</span>
              {row.run_id ? <span className="font-mono text-[11px]">run {row.run_id.slice(0, 8)}</span> : null}
              {row.receipt_id ? <span className="font-mono text-[11px] text-muted-foreground">receipt {row.receipt_id.slice(0, 8)}</span> : null}
              <span className="text-muted-foreground">by {row.created_by}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** Run-side view: which bead(s) this run's task implements, and whether this
 * run's completion has been stamped back to the bead ledger. */
export function RunBeadCorrelationCard({ runId }: { runId: string }) {
  const { apiBase, companyId } = useWorkspace();

  const run = useQuery({
    queryKey: ["hsm", "run-for-correlation", companyId, runId],
    enabled: Boolean(companyId && runId),
    queryFn: () =>
      fetchJson<RunCorrelationEnvelope>(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/agent-runs/${encodeURIComponent(runId)}`),
      ),
  });
  const taskId = run.data?.run?.task_id
    ?? run.data?.task_id
    ?? null;

  const correlations = useQuery({
    queryKey: ["hsm", "run-bead-correlations", companyId, taskId],
    enabled: Boolean(companyId && taskId),
    queryFn: () =>
      fetchJson<{ correlations: Correlation[] }>(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/beads/correlations?task_id=${encodeURIComponent(taskId!)}`),
      ),
  });

  if (!companyId || run.isLoading) return null;
  const rows = correlations.data?.correlations ?? [];
  if (!taskId || rows.length === 0) return null;

  const stampedForThisRun = rows.some((row) => row.phase === "completed" && row.run_id === runId);
  const beadIds = [...new Set(rows.map((row) => row.bead_id))];
  return (
    <div className="rounded-md border border-admin-border bg-card p-3" data-testid="run-bead-correlation">
      <h3 className="text-xs font-medium text-foreground">Bead correlation</h3>
      <p className="mt-1 text-xs text-muted-foreground">
        This run&apos;s task implements {beadIds.map((id) => (
          <span key={id} className="mr-1 font-mono text-[11px] text-foreground">{id}</span>
        ))}
        — completion {stampedForThisRun ? "stamped to the bead ledger with a receipt." : "not yet stamped (the reconciler sweeps every 120s once the run finishes)."}
      </p>
    </div>
  );
}
