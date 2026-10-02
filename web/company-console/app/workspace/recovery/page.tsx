"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import Link from "next/link";
import { AlertCircle, CheckCircle2, Clock3, LoaderCircle, RefreshCw } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";

type RecoveryExecution = {
  id: string;
  proposalTaskId: string;
  failedTaskId: string;
  action: string;
  status: string;
  attemptCount: number;
  nextAttemptAt: string | null;
  leaseExpiresAt: string | null;
  lastError: string | null;
  createdAt: string | null;
  updatedAt: string | null;
  appliedAt: string | null;
};

type JsonObject = Record<string, unknown>;

function objectValue(value: unknown): JsonObject {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as JsonObject
    : {};
}

function stringValue(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value : null;
}

function parseExecution(value: unknown): RecoveryExecution | null {
  const row = objectValue(value);
  if (
    typeof row.id !== "string" ||
    typeof row.proposal_task_id !== "string" ||
    typeof row.failed_task_id !== "string" ||
    typeof row.action !== "string" ||
    typeof row.status !== "string"
  ) return null;

  return {
    id: row.id,
    proposalTaskId: row.proposal_task_id,
    failedTaskId: row.failed_task_id,
    action: row.action,
    status: row.status,
    attemptCount: typeof row.attempt_count === "number" ? row.attempt_count : 0,
    nextAttemptAt: stringValue(row.next_attempt_at),
    leaseExpiresAt: stringValue(row.lease_expires_at),
    lastError: stringValue(row.last_error),
    createdAt: stringValue(row.created_at),
    updatedAt: stringValue(row.updated_at),
    appliedAt: stringValue(row.applied_at),
  };
}

function formatAction(action: string): string {
  switch (action) {
    case "retry": return "Retry failed task";
    case "redecompose": return "Re-decompose work";
    case "cancel_downstream": return "Cancel downstream work";
    default: return action.replaceAll("_", " ");
  }
}

function formatDate(value: string | null): string {
  if (!value) return "—";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "—" : date.toLocaleString();
}

function statusStyle(status: string): string {
  switch (status) {
    case "applied": return "border-emerald-500/30 bg-emerald-500/10 text-emerald-300";
    case "executing": return "border-sky-500/30 bg-sky-500/10 text-sky-300";
    case "failed": return "border-destructive/40 bg-destructive/10 text-destructive";
    default: return "border-amber-500/30 bg-amber-500/10 text-amber-300";
  }
}

function StatusIcon({ status }: { status: string }) {
  if (status === "applied") return <CheckCircle2 className="size-4" aria-hidden="true" />;
  if (status === "executing") return <LoaderCircle className="size-4 animate-spin" aria-hidden="true" />;
  if (status === "failed") return <AlertCircle className="size-4" aria-hidden="true" />;
  return <Clock3 className="size-4" aria-hidden="true" />;
}

export default function WorkspaceRecoveryPage() {
  const { apiBase, companyId } = useWorkspace();
  const [executions, setExecutions] = useState<RecoveryExecution[]>([]);
  const [loadedCompanyId, setLoadedCompanyId] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requestRef = useRef<AbortController | null>(null);

  const refresh = useCallback(async (quiet = false) => {
    requestRef.current?.abort();
    requestRef.current = null;
    if (!companyId) {
      setExecutions([]);
      setLoadedCompanyId(null);
      setError(null);
      setLoading(false);
      setRefreshing(false);
      return;
    }
    const controller = new AbortController();
    requestRef.current = controller;
    if (quiet) setRefreshing(true);
    else setLoading(true);
    setError(null);
    try {
      const response = await fetch(companyOsUrl(
        apiBase,
        `/api/company/companies/${companyId}/recovery-executions?limit=100&offset=0`,
      ), { credentials: "include", cache: "no-store", signal: controller.signal });
      const payload = objectValue(await response.json().catch(() => ({})));
      if (!response.ok) {
        throw new Error(typeof payload.error === "string" ? payload.error : `Recovery history ${response.status}`);
      }
      const rows = Array.isArray(payload.executions) ? payload.executions : [];
      setExecutions(rows.map(parseExecution).filter((row): row is RecoveryExecution => row !== null));
      setLoadedCompanyId(companyId);
    } catch (cause) {
      if (!controller.signal.aborted) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (requestRef.current === controller) {
        requestRef.current = null;
        setLoading(false);
        setRefreshing(false);
      }
    }
  }, [apiBase, companyId]);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(true), 15_000);
    return () => {
      window.clearInterval(timer);
      requestRef.current?.abort();
      requestRef.current = null;
    };
  }, [refresh]);

  const visibleExecutions = loadedCompanyId === companyId ? executions : [];
  const counts = useMemo(() => ({
    pending: visibleExecutions.filter((item) => item.status === "pending").length,
    executing: visibleExecutions.filter((item) => item.status === "executing").length,
    applied: visibleExecutions.filter((item) => item.status === "applied").length,
    failed: visibleExecutions.filter((item) => item.status === "failed").length,
  }), [visibleExecutions]);
  const isLoading = loading || loadedCompanyId !== companyId;

  if (!companyId) return <p className="pc-page-desc">Select a company in the header.</p>;

  return (
    <div className="space-y-6">
      <header className="flex flex-wrap items-start justify-between gap-4 border-b border-admin-border pb-4">
        <div className="space-y-2">
          <p className="pc-page-eyebrow">Workspace · Governed task recovery</p>
          <h1 className="pc-page-title">Recovery</h1>
          <p className="max-w-3xl text-sm leading-relaxed text-muted-foreground">
            Track approved retry and replanning actions. Review a proposal through the task approval flow before it enters this execution queue.
          </p>
        </div>
        <Button variant="outline" size="sm" disabled={loading || refreshing} onClick={() => void refresh(true)}>
          <RefreshCw className={`mr-2 size-4 ${refreshing ? "animate-spin" : ""}`} aria-hidden="true" />
          Refresh
        </Button>
      </header>

      {error ? <div role="alert" className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm">{error}</div> : null}

      <section className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4" aria-label="Recovery status totals">
        {([
          ["Awaiting execution", counts.pending],
          ["Executing", counts.executing],
          ["Applied", counts.applied],
          ["Needs attention", counts.failed],
        ] as const).map(([label, count]) => (
          <div key={label} className="rounded-xl border border-admin-border bg-card p-4">
            <p className="text-xs text-muted-foreground">{label}</p>
            <p className="mt-1 text-2xl font-semibold text-foreground">{count}</p>
          </div>
        ))}
      </section>

      <section className="overflow-hidden rounded-xl border border-admin-border bg-card">
        <div className="border-b border-admin-border px-4 py-3">
          <h2 className="text-sm font-semibold text-foreground">Approved recovery actions</h2>
          <p className="mt-1 text-xs text-muted-foreground">Showing the latest 100 actions. Status totals cover this list. Updates every 15 seconds; this view does not launch retries.</p>
        </div>
        {isLoading ? (
          <p className="px-4 py-8 text-sm text-muted-foreground">Loading recovery history…</p>
        ) : visibleExecutions.length === 0 ? (
          <div className="px-4 py-10 text-center">
            <p className="text-sm font-medium text-foreground">No approved recovery actions</p>
            <p className="mt-1 text-xs text-muted-foreground">When an operator approves a recovery proposal, its execution status will appear here.</p>
          </div>
        ) : (
          <div className="divide-y divide-admin-border">
            {visibleExecutions.map((execution) => (
              <article key={execution.id} className="grid gap-3 px-4 py-4 lg:grid-cols-[minmax(180px,1fr)_minmax(150px,0.7fr)_minmax(150px,0.7fr)_auto] lg:items-center">
                <div className="min-w-0">
                  <p className="font-medium text-foreground">{formatAction(execution.action)}</p>
                  <p className="mt-1 font-mono text-[11px] text-muted-foreground">Execution {execution.id.slice(0, 8)}</p>
                </div>
                <div className="space-y-1 text-xs">
                  <p className="text-muted-foreground">Failed task</p>
                  <Link className="font-mono text-primary underline-offset-4 hover:underline" href={`/workspace/issues?ids=${encodeURIComponent(execution.failedTaskId)}`}>
                    {execution.failedTaskId.slice(0, 8)}
                  </Link>
                </div>
                <div className="space-y-1 text-xs">
                  <p className="text-muted-foreground">Proposal task</p>
                  <Link className="font-mono text-primary underline-offset-4 hover:underline" href={`/workspace/issues?ids=${encodeURIComponent(execution.proposalTaskId)}`}>
                    {execution.proposalTaskId.slice(0, 8)}
                  </Link>
                </div>
                <div className="flex flex-wrap items-center gap-2 lg:justify-end">
                  <span className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs ${statusStyle(execution.status)}`}>
                    <StatusIcon status={execution.status} />
                    {execution.status.replaceAll("_", " ")}
                  </span>
                  <span className="text-xs text-muted-foreground">{execution.attemptCount} attempt{execution.attemptCount === 1 ? "" : "s"}</span>
                </div>
                <div className="text-xs text-muted-foreground lg:col-span-4">
                  {execution.status === "failed" && execution.lastError ? (
                    <p className="text-destructive">Last failure: {execution.lastError.slice(0, 240)}</p>
                  ) : execution.status === "pending" && execution.nextAttemptAt ? (
                    <p>Next attempt: {formatDate(execution.nextAttemptAt)}</p>
                  ) : execution.status === "executing" && execution.leaseExpiresAt ? (
                    <p>Worker lease expires: {formatDate(execution.leaseExpiresAt)}</p>
                  ) : execution.status === "applied" ? (
                    <p>Applied: {formatDate(execution.appliedAt)}</p>
                  ) : (
                    <p>Updated: {formatDate(execution.updatedAt)}</p>
                  )}
                </div>
              </article>
            ))}
          </div>
        )}
      </section>

      <p className="text-xs text-muted-foreground">
        To review a recovery proposal that has not been approved yet, open <Link className="text-primary underline-offset-4 hover:underline" href="/workspace/approvals">Approvals</Link>.
      </p>
    </div>
  );
}
