"use client";

import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/app/components/ui/card";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { ToolApprovalInbox } from "./ToolApprovalInbox";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { isStringValue } from "@/app/lib/json-value";
import type { JsonObject } from "@/app/lib/json-value";
import { useOperatorInbox } from "@/app/lib/hsm-queries";
import { WebAuthnHumanApprovalPanel } from "@/app/components/workspace/WebAuthnHumanApprovalPanel";
import {
  decisionAuthenticationStartBody,
  getPasskey,
  type WebAuthnDecisionTarget,
  type WebAuthnJson,
} from "@/app/lib/webauthn-client";

async function requestDecisionAssertion(
  apiBase: string,
  companyId: string,
  target: WebAuthnDecisionTarget,
): Promise<{ webauthn_ceremony_id: string; webauthn_response: WebAuthnJson }> {
  const result = await fetch(
    companyOsUrl(apiBase, `/api/company/companies/${companyId}/hitl/webauthn/authentication/start`),
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json", "x-hsm-company-id": companyId },
      body: JSON.stringify(decisionAuthenticationStartBody(target)),
    },
  );
  // SAFETY: the WebAuthn start endpoint owns this response contract; ceremony_id and public_key are checked below.
  const started = (await result.json().catch(() => ({}))) as WebAuthnJson & { error?: string };
  if (!result.ok) throw new Error(started.error ?? `WebAuthn approval ${result.status}`);
  if (!started.ceremony_id || !started.public_key)
    throw new Error("WebAuthn approval response is incomplete");
  return {
    webauthn_ceremony_id: String(started.ceremony_id),
    // SAFETY: the start response's checked public_key is the browser WebAuthn request JSON.
    webauthn_response: await getPasskey(started.public_key as WebAuthnJson),
  };
}

export default function WorkspaceApprovalsPage() {
  const qc = useQueryClient();
  const { apiBase, companyId, setPropertiesSelection, companySession, companySelectionPending } =
    useWorkspace();
  const [focusTaskId, setFocusTaskId] = useState<string | null>(null);
  const operatorInbox = useOperatorInbox(apiBase, companyId);
  const isLoading = operatorInbox.isLoading;
  const error = operatorInbox.error;
  const items = operatorInbox.data?.items ?? [];
  const taskItems = useMemo(() => items.filter((item) => item.kind === "task"), [items]);
  const emailItems = useMemo(() => items.filter((item) => item.kind === "email"), [items]);
  const failureItems = useMemo(() => items.filter((item) => item.kind === "failure"), [items]);

  useEffect(() => {
    setFocusTaskId(new URLSearchParams(window.location.search).get("focus"));
  }, []);

  useEffect(() => {
    if (!focusTaskId || taskItems.length === 0) return;
    const task = taskItems.find((item) => String(item.id) === focusTaskId);
    if (!task) return;
    setPropertiesSelection({
      kind: "task",
      id: String(task.id),
      title: String(task.title ?? "Task"),
    });
    requestAnimationFrame(() => {
      document
        .querySelector(`[data-approval-task-row="${CSS.escape(focusTaskId)}"]`)
        ?.scrollIntoView({ block: "center", behavior: "smooth" });
    });
  }, [focusTaskId, taskItems, setPropertiesSelection]);

  const runInbox = useQuery({
    queryKey: ["hsm", "agent-runs-inbox", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/agent-runs?operator_inbox=true&limit=30`,
        ),
      );
      // SAFETY: the operator-inbox endpoint owns this run-list response contract.
      const j = (await r.json().catch(() => ({}))) as {
        runs?: Array<{
          id: string;
          task_id?: string | null;
          status: string;
          summary?: string | null;
          external_system?: string;
          started_at?: string;
          meta?: JsonObject;
        }>;
        error?: string;
      };
      if (!r.ok) throw new Error(j.error ?? `runs ${r.status}`);
      return j.runs ?? [];
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });

  const decideTask = useMutation({
    mutationFn: async ({
      taskId,
      decision_mode,
    }: {
      taskId: string;
      decision_mode: "auto" | "blocked";
    }) => {
      if (!companyId) throw new Error("Select a company before approving a task");
      const reason = decision_mode === "auto" ? "approved_in_ui" : "rejected_in_ui";
      const assertion = await requestDecisionAssertion(apiBase, companyId, {
        kind: "task_decision",
        taskId,
        decisionMode: decision_mode,
        reason,
      });
      const r = await fetch(companyOsUrl(apiBase, `/api/company/tasks/${taskId}/decision`), {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          decision_mode,
          actor: "approvals_ui",
          reason,
          ...assertion,
        }),
      });
      // SAFETY: the decision endpoint owns this small error envelope.
      const j = (await r.json().catch(() => ({}))) as { error?: string };
      if (!r.ok) throw new Error(j.error ?? `decision ${r.status}`);
      return j;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "operator-inbox", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "ops-overview", apiBase, companyId] });
    },
  });

  const approveChannelCompletion = useMutation({
    mutationFn: async ({
      taskId,
      sourceChannelId,
      sourceMessageId,
    }: {
      taskId: string;
      sourceChannelId: string;
      sourceMessageId: string;
    }) => {
      if (!companyId) throw new Error("Select a company before approving completion");
      const assertion = await requestDecisionAssertion(apiBase, companyId, {
        kind: "task_state_decision",
        taskId,
        state: "done",
        sourceChannelId,
        sourceMessageId,
      });
      const response = await fetch(companyOsUrl(apiBase, `/api/company/tasks/${taskId}/state`), {
        method: "PATCH",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          state: "done",
          actor: "approvals_ui",
          reason: "approved_channel_completion",
          source_channel_id: sourceChannelId,
          source_message_id: sourceMessageId,
          ...assertion,
        }),
      });
      // SAFETY: the completion endpoint owns this small error envelope.
      const body = (await response.json().catch(() => ({}))) as { error?: string };
      if (!response.ok) throw new Error(body.error ?? `completion decision ${response.status}`);
      return body;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "operator-inbox", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "ops-overview", apiBase, companyId] });
    },
  });

  const decideEmail = useMutation({
    mutationFn: async ({
      itemId,
      decision,
    }: {
      itemId: string;
      decision: "approve" | "reject";
    }) => {
      if (!companyId) throw new Error("Select a company before approving an email");
      const reason = decision === "approve" ? "approved_in_ui" : "rejected_in_ui";
      const assertion = await requestDecisionAssertion(apiBase, companyId, {
        kind: "email_decision",
        itemId,
        decision,
        reason,
      });
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/email/operator-queue/${itemId}/decision`),
        {
          method: "POST",
          credentials: "include",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            decision,
            actor: "company_owner",
            reason,
            ...assertion,
          }),
        },
      );
      // SAFETY: the email decision endpoint owns this small error envelope.
      const j = (await r.json().catch(() => ({}))) as { error?: string };
      if (!r.ok) throw new Error(j.error ?? `email decision ${r.status}`);
      return j;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "operator-inbox", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "ops-overview", apiBase, companyId] });
    },
  });

  if (!companyId) {
    return <p className="pc-page-desc">Select a company in the header.</p>;
  }

  const toolInbox =
    !companySelectionPending &&
    companySession?.companyId === companyId &&
    ["owner", "admin"].includes(companySession.role?.toLowerCase() ?? "") ? (
      <ToolApprovalInbox
        key={`${companyId}:${companySession.principal}`}
        companyId={companyId}
        principal={companySession.principal}
      />
    ) : null;

  if (error) {
    return (
      <div className="space-y-4">
        {toolInbox}
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm">
          {error instanceof Error ? error.message : String(error)}
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <div>
        <p className="pc-page-eyebrow">Review</p>
        <h1 className="pc-page-title">Inbox</h1>
        <p className="pc-page-desc">
          Review requests, drafts, and failures that agents escalated to you. For the full backlog,
          open{" "}
          <Link
            href="/workspace/issues?view=pending_approvals"
            className="text-primary underline-offset-4 hover:underline"
          >
            Tasks
          </Link>
          .
        </p>
      </div>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <CardTitle className="text-base">Tasks, drafts and failures</CardTitle>
          <CardDescription>What is waiting right now</CardDescription>
        </CardHeader>
        <CardContent className="grid gap-2 md:grid-cols-4">
          <div className="rounded-xl border border-admin-border bg-black/10 p-3">
            <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
              Total
            </p>
            <p className="mt-1 text-lg font-medium text-foreground">
              {operatorInbox.data?.counts?.total ?? 0}
            </p>
          </div>
          <div className="rounded-xl border border-admin-border bg-black/10 p-3">
            <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
              Tasks
            </p>
            <p className="mt-1 text-lg font-medium text-foreground">{taskItems.length}</p>
          </div>
          <div className="rounded-xl border border-admin-border bg-black/10 p-3">
            <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
              Email drafts
            </p>
            <p className="mt-1 text-lg font-medium text-foreground">{emailItems.length}</p>
          </div>
          <div className="rounded-xl border border-admin-border bg-black/10 p-3">
            <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
              Failures
            </p>
            <p className="mt-1 text-lg font-medium text-foreground">
              {failureItems.length + (runInbox.data?.length ?? 0)}
            </p>
          </div>
        </CardContent>
      </Card>

      {toolInbox}
      <WebAuthnHumanApprovalPanel apiBase={apiBase} companyId={companyId} />

      {(operatorInbox.data?.lanes?.length ?? 0) > 0 ? (
        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-2">
            <CardTitle className="text-base">Queue lanes</CardTitle>
            <CardDescription>Response expectations by category</CardDescription>
          </CardHeader>
          <CardContent className="grid gap-2 md:grid-cols-3">
            {(operatorInbox.data?.lanes ?? []).map((lane) => (
              <div key={lane.id} className="rounded-xl border border-admin-border bg-black/10 p-3">
                <p className="text-sm font-medium text-foreground">{lane.label}</p>
                <p className="mt-1 text-[11px] text-muted-foreground">
                  {lane.item_kinds.join(", ")} {lane.sla ? `· respond within ${lane.sla}` : ""}
                </p>
              </div>
            ))}
          </CardContent>
        </Card>
      ) : null}

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <CardTitle className="text-base">Tasks awaiting approval</CardTitle>
          <CardDescription>
            {isLoading
              ? "Loading…"
              : `${taskItems.length} task${taskItems.length === 1 ? "" : "s"}`}
          </CardDescription>
        </CardHeader>
        <CardContent className="p-0">
          <div className="h-[min(70vh,560px)] max-w-full overflow-auto">
            <div className="min-w-[720px]">
              <div className="pc-table-header grid-cols-[120px_1fr_56px_120px_220px]">
                <span>Key</span>
                <span>Title</span>
                <span>Pri</span>
                <span>Status</span>
                <span>Actions</span>
              </div>
              {isLoading ? (
                Array.from({ length: 6 }).map((_, i) => (
                  <div key={i} className="flex gap-2 border-b border-admin-border px-4 py-3">
                    <Skeleton className="h-4 w-20" />
                    <Skeleton className="h-4 flex-1" />
                  </div>
                ))
              ) : taskItems.length === 0 ? (
                <p className="px-4 py-8 text-sm text-muted-foreground">
                  No tasks waiting for approval.
                </p>
              ) : (
                taskItems.map((task) => {
                  const completionMatch =
                    /^channel_decision_request:([0-9a-f-]{36}):([0-9a-f-]{36})$/i.exec(
                      String(task.status_reason ?? ""),
                    );
                  const sourceChannelId = completionMatch?.[1];
                  const sourceMessageId = completionMatch?.[2];
                  return (
                    <div
                      key={task.id}
                      data-approval-task-row={String(task.id)}
                      className={`pc-table-row grid grid-cols-[120px_1fr_56px_120px_220px] gap-2 items-center ${
                        focusTaskId === String(task.id)
                          ? "bg-amber-500/10 ring-1 ring-amber-400/40"
                          : ""
                      }`}
                    >
                      <span className="font-mono text-xs text-primary">
                        {String(task.id).slice(0, 8)}
                      </span>
                      <button
                        type="button"
                        className="truncate text-left font-medium text-foreground hover:underline"
                        onClick={() =>
                          setPropertiesSelection({
                            kind: "task",
                            id: String(task.id),
                            title: String(task.title ?? "Task"),
                          })
                        }
                      >
                        {String(task.title)}
                      </button>
                      <span className="font-mono text-xs text-muted-foreground">
                        {String(task.priority ?? "0")}
                      </span>
                      <span>
                        <Badge variant="secondary" className="font-mono text-[10px]">
                          {String(task.state)}
                        </Badge>
                      </span>
                      <span>
                        <div className="flex flex-wrap gap-1.5">
                          <Button
                            variant="secondary"
                            size="xs"
                            disabled={decideTask.isPending || approveChannelCompletion.isPending}
                            onClick={() => {
                              if (sourceChannelId && sourceMessageId) {
                                approveChannelCompletion.mutate({
                                  taskId: String(task.id),
                                  sourceChannelId,
                                  sourceMessageId,
                                });
                              } else {
                                decideTask.mutate({
                                  taskId: String(task.id),
                                  decision_mode: "auto",
                                });
                              }
                            }}
                          >
                            {sourceMessageId ? "Approve done" : "Approve"}
                          </Button>
                          <Button
                            variant="destructive"
                            size="xs"
                            disabled={decideTask.isPending}
                            onClick={() =>
                              decideTask.mutate({
                                taskId: String(task.id),
                                decision_mode: "blocked",
                              })
                            }
                          >
                            Reject
                          </Button>
                          <Button variant="outline" size="xs" asChild>
                            <Link
                              href={`/workspace/issues?focus=${encodeURIComponent(String(task.id))}`}
                            >
                              Open
                            </Link>
                          </Button>
                        </div>
                      </span>
                    </div>
                  );
                })
              )}
            </div>
          </div>
        </CardContent>
      </Card>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <CardTitle className="text-base">Runs needing your attention</CardTitle>
          <CardDescription>
            {(runInbox.data?.length ?? 0) > 0
              ? `${runInbox.data?.length ?? 0} run(s) waiting for review`
              : "No escalated runs right now"}
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-2">
          {runInbox.isLoading ? (
            <Skeleton className="h-20 w-full" />
          ) : runInbox.error ? (
            <p className="text-sm text-destructive">
              {runInbox.error instanceof Error ? runInbox.error.message : String(runInbox.error)}
            </p>
          ) : (runInbox.data?.length ?? 0) === 0 ? (
            <p className="text-sm text-muted-foreground">
              No escalated runs in the current window.
            </p>
          ) : (
            runInbox.data?.map((run) => {
              const mode = isStringValue(run.meta?.execution_mode)
                ? run.meta.execution_mode
                : "unknown";
              return (
                <div
                  key={run.id}
                  className="rounded-lg border border-admin-border bg-black/10 px-3 py-2"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <p className="text-sm font-medium text-foreground">
                      {run.summary?.trim() || `Run ${run.id.slice(0, 8)}`}
                    </p>
                    <Badge
                      variant={run.status === "error" ? "destructive" : "outline"}
                      className="font-mono text-[10px]"
                    >
                      {run.status}
                    </Badge>
                  </div>
                  <p className="mt-1 font-mono text-[10px] text-muted-foreground">
                    {run.external_system ?? "system"} · mode {mode}
                    {run.task_id ? ` · task ${run.task_id.slice(0, 8)}…` : ""}
                  </p>
                  <div className="mt-2">
                    {run.task_id ? (
                      <Link
                        href={`/workspace/issues?focus=${encodeURIComponent(String(run.task_id))}`}
                        className="inline-flex items-center rounded-lg border border-[#3a3a3c] bg-transparent px-3 py-1.5 font-sans text-[13px] font-medium text-[#8e8e93] transition-colors duration-[130ms] hover:bg-white/[0.06] hover:text-[#ebebf5]"
                      >
                        Open task
                      </Link>
                    ) : null}
                  </div>
                </div>
              );
            })
          )}
        </CardContent>
      </Card>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <CardTitle className="text-base">Email drafts to review</CardTitle>
          <CardDescription>
            {isLoading
              ? "Loading…"
              : `${emailItems.length} email draft${emailItems.length === 1 ? "" : "s"}`}
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-2">
          {emailItems.length === 0 ? (
            <p className="text-sm text-muted-foreground">
              No pending email replies right now. Connect business email and let agents propose
              drafts here.
            </p>
          ) : (
            emailItems.map((item) => (
              <div key={item.id} className="rounded-xl border border-admin-border bg-black/10 p-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <p className="text-sm font-medium text-foreground">{item.title}</p>
                  <span className="font-mono text-[10px] text-muted-foreground">
                    {item.mailbox ?? "mailbox"}
                  </span>
                </div>
                <p className="mt-1 text-xs text-muted-foreground">
                  From: {item.from_address ?? "unknown"}
                </p>
                <p className="mt-2 line-clamp-3 text-xs text-muted-foreground">
                  {item.body_text ?? "No body preview."}
                </p>
                <div className="mt-2 rounded-md border border-admin-border/70 bg-black/20 p-2">
                  <p className="text-[10px] uppercase tracking-wide text-muted-foreground">
                    Suggested reply
                  </p>
                  <p className="mt-1 whitespace-pre-wrap text-xs text-foreground">
                    {item.suggested_reply ?? "No draft yet. Agent needs to propose a reply first."}
                  </p>
                </div>
                <div className="mt-3 flex flex-wrap gap-2">
                  <Button
                    size="xs"
                    variant="secondary"
                    disabled={!item.suggested_reply || decideEmail.isPending}
                    onClick={() => decideEmail.mutate({ itemId: item.id, decision: "approve" })}
                  >
                    Approve draft
                  </Button>
                  <Button
                    size="xs"
                    variant="outline"
                    disabled={decideEmail.isPending}
                    onClick={() => decideEmail.mutate({ itemId: item.id, decision: "reject" })}
                  >
                    Reject
                  </Button>
                </div>
                <p className="mt-2 text-[11px] text-muted-foreground">
                  Approval does not send this email. Provider delivery is a separate, receipt-backed
                  action.
                </p>
              </div>
            ))
          )}
        </CardContent>
      </Card>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <CardTitle className="text-base">Recent errors</CardTitle>
          <CardDescription>{failureItems.length} issues to review</CardDescription>
        </CardHeader>
        <CardContent className="space-y-2">
          {failureItems.length === 0 ? (
            <p className="text-sm text-muted-foreground">No recent errors.</p>
          ) : (
            failureItems.slice(0, 20).map((failure) => (
              <div
                key={failure.id}
                className="rounded-lg border border-admin-border bg-black/10 px-3 py-2"
              >
                <p className="text-sm font-medium text-foreground">{String(failure.title)}</p>
                <p className="text-[11px] text-muted-foreground">
                  confidence {String(failure.confidence ?? "n/a")}
                </p>
              </div>
            ))
          )}
        </CardContent>
      </Card>
    </div>
  );
}
