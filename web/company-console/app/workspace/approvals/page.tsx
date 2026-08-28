"use client";

import Link from "next/link";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { taskToPcIssue } from "@/app/lib/hsm-api-adapter";
import type { HsmTaskRow } from "@/app/lib/hsm-api-types";
import { useCompanyTasks, usePatchTask } from "@/app/lib/hsm-queries";

function needsAdminDecision(task: HsmTaskRow): boolean {
  return task.decision_mode === "admin_required";
}

function needsReviewAction(task: HsmTaskRow): boolean {
  const rs = task.review_state ?? "none";
  return rs === "pending_review" || rs === "pending_approval";
}

export default function WorkspaceApprovalsPage() {
  const { apiBase, companyId, companies, setPropertiesSelection } = useWorkspace();
  const company = companies.find((c) => c.id === companyId);
  const prefix = (company?.issue_key_prefix ?? "HSM").toUpperCase();

  const { data: tasks = [], isLoading, error } = useCompanyTasks(apiBase, companyId);
  const patchTask = usePatchTask(apiBase, companyId);

  const adminTasks = tasks
    .filter(needsAdminDecision)
    .sort((a, b) => (b.priority ?? 0) - (a.priority ?? 0));

  const reviewTasks = tasks
    .filter(needsReviewAction)
    .sort((a, b) => (b.priority ?? 0) - (a.priority ?? 0));

  const pending = adminTasks;
  const pcRows = pending.map((t) => ({ task: t, issue: taskToPcIssue(t, prefix) }));
  const reviewRows = reviewTasks.map((t) => ({ task: t, issue: taskToPcIssue(t, prefix) }));

  if (!companyId) {
    return <p className="pc-page-desc">Select a company in the header.</p>;
  }

  if (error) {
    return (
      <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm">
        {error instanceof Error ? error.message : String(error)}
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <div>
        <p className="pc-page-eyebrow">Control plane</p>
        <h1 className="pc-page-title">Approvals</h1>
        <p className="pc-page-desc">
          Tasks with <span className="font-mono text-xs">decision_mode = admin_required</span> after policy evaluation.
          Resolve in the{" "}
          <Link href="/workspace/issues?view=pending_approvals" className="text-primary underline-offset-4 hover:underline">
            Issues
          </Link>{" "}
          queue or legacy console for task decisions.
        </p>
      </div>

      {/* Review chain section */}
      {(isLoading || reviewRows.length > 0) && (
        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-2">
            <CardTitle className="text-base">Review chain</CardTitle>
            <CardDescription>
              {isLoading ? "Loading…" : `${reviewRows.length} task${reviewRows.length === 1 ? "" : "s"} pending review or approval`}
            </CardDescription>
          </CardHeader>
          <CardContent className="p-0">
            <ScrollArea className="h-[min(40vh,320px)]">
              <div className="min-w-[760px]">
                <div className="pc-table-header grid-cols-[120px_1fr_140px_180px]">
                  <span>Key</span>
                  <span>Title</span>
                  <span>Review state</span>
                  <span>Actions</span>
                </div>
                {isLoading
                  ? Array.from({ length: 3 }).map((_, i) => (
                      <div key={i} className="flex gap-2 border-b border-admin-border px-4 py-3">
                        <Skeleton className="h-4 w-20" />
                        <Skeleton className="h-4 flex-1" />
                      </div>
                    ))
                  : reviewRows.map(({ task, issue }) => {
                      const rs = task.review_state ?? "none";
                      return (
                        <div
                          key={task.id}
                          className="pc-table-row grid grid-cols-[120px_1fr_140px_180px] gap-2 items-center"
                        >
                          <span className="font-mono text-xs text-primary">{issue.identifier}</span>
                          <button
                            type="button"
                            className="truncate text-left font-medium text-foreground hover:underline"
                            onClick={() =>
                              setPropertiesSelection({
                                kind: "task",
                                id: task.id,
                                title: `${issue.identifier} · ${issue.title}`,
                              })
                            }
                          >
                            {issue.title}
                          </button>
                          <span>
                            <Badge
                              variant="outline"
                              className={`font-mono text-[9px] ${rs === "pending_approval" ? "border-[#4A9E5C]/40 text-[#7EE787]" : "border-warn/50 text-warn"}`}
                            >
                              {rs.replace(/_/g, " ")}
                            </Badge>
                            {task.reviewer_persona && (
                              <span className="ml-1 font-mono text-[9px] text-muted-foreground">
                                {task.reviewer_persona}
                              </span>
                            )}
                          </span>
                          <span className="flex gap-1">
                            {rs === "pending_review" && (
                              <Button
                                size="xs"
                                variant="outline"
                                className="font-mono text-[10px] text-primary border-primary/40"
                                disabled={patchTask.isPending}
                                onClick={() =>
                                  patchTask.mutate({
                                    taskId: task.id,
                                    patch: {
                                      review_state: task.approver_persona ? "pending_approval" : "reviewed",
                                    },
                                  })
                                }
                              >
                                ✓ Mark Reviewed
                              </Button>
                            )}
                            {rs === "pending_approval" && (
                              <Button
                                size="xs"
                                variant="outline"
                                className="font-mono text-[10px] text-[#7EE787] border-[#4A9E5C]/40"
                                disabled={patchTask.isPending}
                                onClick={() =>
                                  patchTask.mutate({ taskId: task.id, patch: { review_state: "approved" } })
                                }
                              >
                                ✓ Approve
                              </Button>
                            )}
                            <Button
                              size="xs"
                              variant="outline"
                              className="font-mono text-[10px] text-destructive border-destructive/40"
                              disabled={patchTask.isPending}
                              onClick={() =>
                                patchTask.mutate({ taskId: task.id, patch: { review_state: "rejected" } })
                              }
                            >
                              ✗ Reject
                            </Button>
                          </span>
                        </div>
                      );
                    })}
              </div>
            </ScrollArea>
          </CardContent>
        </Card>
      )}

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <CardTitle className="text-base">Pending board / admin attention</CardTitle>
          <CardDescription>
            {isLoading ? "Loading…" : `${pending.length} task${pending.length === 1 ? "" : "s"}`}
          </CardDescription>
        </CardHeader>
        <CardContent className="p-0">
          <ScrollArea className="h-[min(70vh,560px)]">
            <div className="min-w-[720px]">
              <div className="pc-table-header grid-cols-[120px_1fr_56px_120px_120px]">
                <span>Key</span>
                <span>Title</span>
                <span>Pri</span>
                <span>Status</span>
                <span>Actions</span>
              </div>
              {isLoading
                ? Array.from({ length: 6 }).map((_, i) => (
                    <div key={i} className="flex gap-2 border-b border-admin-border px-4 py-3">
                      <Skeleton className="h-4 w-20" />
                      <Skeleton className="h-4 flex-1" />
                    </div>
                  ))
                : pcRows.length === 0
                  ? (
                      <p className="px-4 py-8 text-sm text-muted-foreground">
                        No tasks awaiting admin approval for this company.
                      </p>
                    )
                  : pcRows.map(({ task, issue }) => (
                      <div
                        key={task.id}
                        className="pc-table-row grid grid-cols-[120px_1fr_56px_120px_120px] gap-2 items-center"
                      >
                        <span className="font-mono text-xs text-primary">{issue.identifier}</span>
                        <button
                          type="button"
                          className="truncate text-left font-medium text-foreground hover:underline"
                          onClick={() =>
                            setPropertiesSelection({
                              kind: "task",
                              id: task.id,
                              title: `${issue.identifier} · ${issue.title}`,
                            })
                          }
                        >
                          {issue.title}
                        </button>
                        <span className="font-mono text-xs text-muted-foreground">{issue.priority}</span>
                        <span>
                          <Badge variant="secondary" className="font-mono text-[10px]">
                            {issue.status}
                          </Badge>
                        </span>
                        <span>
                          <Button variant="outline" size="xs" asChild>
                            <Link href={`/workspace/issues?focus=${encodeURIComponent(task.id)}`}>Open in Issues</Link>
                          </Button>
                        </span>
                      </div>
                    ))}
            </div>
          </ScrollArea>
        </CardContent>
      </Card>
    </div>
  );
}
