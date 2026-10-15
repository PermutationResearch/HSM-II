"use client";

import { useState } from "react";
import Link from "next/link";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { getConsoleApiBase } from "@/app/lib/console-api-base";
import { useCompanyTasks, useOperatorInbox } from "@/app/lib/hsm-queries";
import { projectAttentionInbox, loadAttentionReviews, acknowledgeAttentionReview } from "@/app/lib/attention-inbox";
import type { WorkspaceReadinessSnapshot } from "@/app/lib/workspace-readiness";
import { useQuery } from "@tanstack/react-query";
import { invokeCompanyOsAction } from "@/app/lib/generated/company-os-action-system";
import type { AttentionRecord } from "@/app/lib/attention-inbox";

type RefreshResult = { data?: WorkspaceReadinessSnapshot; result?: WorkspaceReadinessSnapshot };
export function WorkspaceControlPanel() {
  const { companyId, companySession, refreshWorkspace } = useWorkspace();
  const api = getConsoleApiBase();
  const inbox = useOperatorInbox(api, companyId);
  const tasks = useCompanyTasks(api, companyId);
  const reviewSessionKey = `attention-review:${companySession?.principal ?? ""}`.toLowerCase();
  const reviews = useQuery({
    queryKey: ["hsm", "attention-reviews", api, companyId, reviewSessionKey], enabled: Boolean(companyId && companySession),
    queryFn: () => loadAttentionReviews(api, companyId!, reviewSessionKey),
  });
  const [reviewing, setReviewing] = useState<string | null>(null);
  const approvals = useQuery({
    queryKey: ["hsm", "attention-approvals", api, companyId], enabled: Boolean(companyId),
    queryFn: async (): Promise<AttentionRecord[]> => {
      const response = await fetch(`${api}/api/company/companies/${companyId}/workflow-approvals?status=pending&limit=100`);
      if (!response.ok) throw new Error(`Approvals unavailable (${response.status})`);
      const payload: unknown = await response.json();
      if (!payload || typeof payload !== "object" || !("approvals" in payload) || !Array.isArray(payload.approvals)) throw new Error("Invalid approval records");
      return payload.approvals.flatMap((value: unknown) => {
        if (!value || typeof value !== "object" || !("id" in value) || typeof value.id !== "string") return [];
        const row = value as Record<string, unknown>;
        const workflow = row.workflow as Record<string, unknown> | undefined;
        return [{kind: "approval", id: value.id, title: typeof row.action_type === "string" ? row.action_type : "Approval requested", state: "pending",
          owner: null,
          taskId: typeof workflow?.task_id === "string" ? workflow.task_id : undefined,
          evidence: [`approval:${value.id}`, ...(typeof row.requested_by === "string" ? [`Requested by: ${row.requested_by}`] : []), ...(typeof workflow?.run_id === "string" ? [`run:${workflow.run_id}`] : [])]}];
      });
    },
  });
  const [snapshot, setSnapshot] = useState<WorkspaceReadinessSnapshot | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const attention = projectAttentionInbox([
    ...(approvals.data ?? []),
    ...(inbox.data?.items ?? []).map((item) => ({ kind: item.kind, id: item.id, title: item.title,
      state: item.state, priority: item.priority, owner: typeof item.owner === "string" ? item.owner
        : item.kind === "task" ? tasks.data?.find((task) => task.id === item.id)?.owner_persona ?? null : null })),
    ...(tasks.data ?? []).filter((task) => ["done", "closed"].includes(task.state)).map((task) => ({
      kind: "task", id: task.id, title: task.title, state: task.state, owner: task.owner_persona,
      reviewVersion: task.run?.run_id ?? task.run?.finished_at ?? undefined,
      evidence: task.run?.run_id ? [`task:${task.id}`, `run:${task.run.run_id}`] : [`task:${task.id}`],
    })),
  ]).filter((item) => item.category !== "review" || !reviews.data?.reviewed.includes(item.key));
  async function acknowledge(key: string) {
    if (!companyId || !companySession || !reviews.data || reviewing) return;
    setReviewing(key); setError(null);
    try {
      await acknowledgeAttentionReview(api, companyId, reviewSessionKey, reviews.data, key);
      await reviews.refetch();
    } catch (cause) { setError(cause instanceof Error ? cause.message : "Review acknowledgement failed"); }
    finally { setReviewing(null); }
  }
  async function refresh() {
    setBusy(true); setError(null);
    try {
      const result = await invokeCompanyOsAction({ action: "cockpit.refresh" }, {
        refreshCockpit: async () => {
          const response = await fetch("/api/workspace-control", { cache: "no-store" });
          if (!response.ok) throw new Error(`Readiness check failed (${response.status})`);
          const body: RefreshResult = await response.json();
          return body.data ?? body.result;
        },
        dispatchCommand: async () => { throw new Error("Use governed command dispatch"); },
      }).completion;
      if (result.status !== "succeeded") throw new Error(result.error ?? "Refresh failed");
      const data = result.data as WorkspaceReadinessSnapshot | undefined;
      if (!data || data.schema !== "hsm.company_os.workspace_readiness.v1") throw new Error("Readiness evidence unavailable");
      setSnapshot(data);
      await Promise.all([refreshWorkspace(), inbox.refetch(), tasks.refetch(), approvals.refetch(), reviews.refetch()]);
    } catch (cause) { setError(cause instanceof Error ? cause.message : "Refresh failed"); }
    finally { setBusy(false); }
  }
  return <section className="space-y-4 border-b border-border py-5" aria-label="Workspace control">
    <div className="flex flex-wrap items-center justify-between gap-3">
      <div><h2 className="text-base font-semibold">Workspace readiness and attention</h2>
        <p className="text-sm text-muted-foreground">Inspect each connection and review work that needs a person.</p></div>
      <button type="button" onClick={() => void refresh()} disabled={busy} className="rounded border border-border px-3 py-2 text-sm">
        {busy ? "Checking…" : "Refresh cockpit"}</button>
    </div>
    {error && <p role="alert" className="text-sm text-red-600">{error}</p>}
    {!snapshot && <p className="text-sm text-muted-foreground">Run Refresh cockpit to collect readiness evidence.</p>}
    {snapshot && <>
      <p role="status" className="text-sm">{snapshot.ready ? "All readiness checks verified" : snapshot.runtimeReady ? "Services available; connection checks remain" : "Workspace needs recovery"}</p>
      <ul className="grid gap-2 sm:grid-cols-2">{snapshot.checks.map((check) => <li key={check.id} className="rounded border border-border p-3 text-sm">
        <span className="font-medium">{check.label}: {check.status}</span><p className="text-muted-foreground">{check.message}</p>
      </li>)}</ul>
      <details><summary className="cursor-pointer text-sm">Recovery evidence</summary>
        <ul className="space-y-2 py-2">{snapshot.recovery.map((item) => <li key={item.kind} className="text-sm">
          <strong>{item.kind}</strong>: {item.message}{item.ownerPid ? ` · Owner process ${item.ownerPid}` : ""}
          <p className="text-muted-foreground">Affects: {item.affectedServices.join(", ") || "No service change"}</p>
        </li>)}</ul>
        <p className="text-sm">Start or reuse the local workspace from Tern’s Start Company OS action or <code>company-os action invoke workspace.start --json</code>.</p>
      </details>
    </>}
    <div><h3 className="text-sm font-semibold">Attention inbox</h3>
      {!companyId && <p className="text-sm text-muted-foreground">Select a company to load attention records.</p>}
      {companyId && (inbox.isError || tasks.isError || approvals.isError || reviews.isError) && <p role="alert" className="text-sm">Some attention records could not load. Refresh to retry.</p>}
      {companyId && !attention.length && <p className="text-sm text-muted-foreground">{inbox.isLoading || tasks.isLoading ? "Loading records…" : "No attention records returned."}</p>}
      <ul className="divide-y divide-border">{attention.map((item) => <li key={item.key} className="py-3 text-sm">
        <div className="flex justify-between gap-3"><span>{item.title} · {item.category}</span><Link className="text-primary underline" href={item.permittedAction.href}>{item.permittedAction.label}</Link></div>
        <p className="text-muted-foreground">Owner: {item.owner}</p><p className="break-all text-xs text-muted-foreground">Evidence: {item.evidence.join(" · ")}</p>
        {item.category === "review" && <button type="button" disabled={!reviews.data || !companySession || Boolean(reviewing)} className="mt-2 text-primary underline" onClick={() => void acknowledge(item.key)}>{reviewing === item.key ? "Saving review…" : "Mark reviewed"}</button>}
      </li>)}</ul>
    </div>
    <Link href="/workspace/task-workspaces" className="text-sm text-primary underline">Open resumable task workspaces</Link>
  </section>;
}
