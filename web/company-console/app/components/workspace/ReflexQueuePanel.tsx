"use client";

import { useMemo, useState } from "react";
import { Check, Loader2, Play, RefreshCw, X } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import {
  useReRunTraceSkillPromotionMutation,
  useReflexQueue,
  useVerifyTraceSkillPromotionMutation,
} from "@/app/lib/hsm-queries";
import type { HsmReflexQueueItem } from "@/app/lib/hsm-api-types";

type Props = {
  apiBase: string;
  companyId: string;
};

function taxonomySummary(item: HsmReflexQueueItem): string {
  const cats = item.error_taxonomy?.categories;
  if (Array.isArray(cats) && cats.length > 0) {
    return cats.map(String).join(", ");
  }
  return item.source_outcome || "—";
}

export function ReflexQueuePanel({ apiBase, companyId }: Props) {
  const { data: queue = [], isLoading, refetch, isFetching } = useReflexQueue(apiBase, companyId);
  const reRunMut = useReRunTraceSkillPromotionMutation(apiBase, companyId);
  const verifyMut = useVerifyTraceSkillPromotionMutation(apiBase, companyId);

  const [taskIds, setTaskIds] = useState<Record<string, string>>({});
  const [evalRunIds, setEvalRunIds] = useState<Record<string, string>>({});

  const pending = useMemo(() => queue.filter((q) => q.status === "proposed"), [queue]);

  // Pre-fill re-run task_id from originating trace when available.
  const defaultTaskId = (item: HsmReflexQueueItem) =>
    taskIds[item.id] ?? item.trace_task_id ?? "";

  async function runReRun(item: HsmReflexQueueItem) {
    const taskId = defaultTaskId(item).trim();
    if (!taskId) throw new Error("task_id required for re-run");
    await reRunMut.mutateAsync({
      promotionId: item.id,
      taskId,
      skillSlug: item.skill_snapshot_slug || item.proposed_skill_slug,
    });
  }

  async function approve(item: HsmReflexQueueItem) {
    const regressionEvalRunId = (evalRunIds[item.id] ?? "").trim();
    if (!regressionEvalRunId) throw new Error("regression eval run_id required for approval");
    await verifyMut.mutateAsync({
      promotionId: item.id,
      decision: "approve",
      regressionEvalRunId,
    });
  }

  async function reject(item: HsmReflexQueueItem) {
    await verifyMut.mutateAsync({ promotionId: item.id, decision: "reject" });
  }

  return (
    <Card>
      <CardHeader className="flex flex-row items-start justify-between gap-4">
        <div>
          <CardTitle className="text-base">Reflex queue</CardTitle>
          <CardDescription>
            Failed run → trace + skill snapshot → proposed patch → re-run → verify.
            Verification leaves the proposal inactive; separate review and activation are required.
          </CardDescription>
        </div>
        <Button type="button" variant="outline" size="sm" disabled={isFetching} onClick={() => void refetch()}>
          {isFetching ? <Loader2 className="h-4 w-4 animate-spin" /> : <RefreshCw className="h-4 w-4" />}
        </Button>
      </CardHeader>
      <CardContent className="space-y-4">
        {isLoading ? <Loader2 className="h-6 w-6 animate-spin text-muted-foreground" /> : null}
        {!isLoading && pending.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            No failure proposals in queue. Enable with{" "}
            <code className="rounded bg-muted px-1">HSM_TRACE2SKILL_REFLEX=1</code> (default on).
          </p>
        ) : null}

        {(reRunMut.error || verifyMut.error) && (
          <p className="text-sm text-destructive">{reRunMut.error?.message || verifyMut.error?.message}</p>
        )}

        <ul className="space-y-4">
          {pending.map((item) => (
            <li key={item.id} className="rounded-xl border border-admin-border p-4 text-sm">
              <div className="flex flex-wrap items-center gap-2">
                <span className="font-medium">{item.proposed_name}</span>
                <Badge variant="outline">{item.proposed_skill_slug}</Badge>
                <Badge variant={item.source_outcome === "success" ? "secondary" : "destructive"}>
                  {item.source_outcome}
                </Badge>
                {item.re_run_outcome ? (
                  <Badge variant={item.re_run_outcome === "success" ? "default" : "destructive"}>
                    re-run: {item.re_run_outcome}
                  </Badge>
                ) : null}
              </div>
              <p className="mt-1 text-xs text-muted-foreground">
                trace {item.trace_id.slice(0, 8)}… · taxonomy: {taxonomySummary(item)}
                {item.skill_snapshot_body_hash ? (
                  <> · skill hash {item.skill_snapshot_body_hash.slice(0, 12)}…</>
                ) : null}
              </p>
              <pre className="mt-3 max-h-48 overflow-auto whitespace-pre-wrap rounded-lg bg-muted/40 p-3 text-xs">
                {item.proposed_body}
              </pre>
              <div className="mt-3 grid gap-2 sm:grid-cols-[1fr_1fr_auto_auto_auto] sm:items-end">
                <div>
                  <Label className="text-xs">Re-run task_id</Label>
                  <Input
                    className="font-mono text-xs"
                    placeholder="uuid of task to re-execute"
                    value={defaultTaskId(item)}
                    onChange={(e) => setTaskIds((s) => ({ ...s, [item.id]: e.target.value }))}
                  />
                </div>
                <div>
                  <Label className="text-xs">Regression eval run_id</Label>
                  <Input
                    className="font-mono text-xs"
                    placeholder="passed eval UUID for this revision"
                    value={evalRunIds[item.id] ?? ""}
                    onChange={(e) => setEvalRunIds((s) => ({ ...s, [item.id]: e.target.value }))}
                  />
                </div>
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  disabled={reRunMut.isPending}
                  onClick={() => void runReRun(item).catch(() => undefined)}
                >
                  {reRunMut.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : <Play className="h-4 w-4" />}
                  Re-run
                </Button>
                <Button
                  type="button"
                  size="sm"
                  disabled={verifyMut.isPending}
                  onClick={() => void approve(item).catch(() => undefined)}
                >
                  {verifyMut.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : <Check className="h-4 w-4" />}
                  Verify candidate
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={verifyMut.isPending}
                  onClick={() => void reject(item).catch(() => undefined)}
                >
                  <X className="h-4 w-4" />
                  Reject
                </Button>
              </div>
            </li>
          ))}
        </ul>
      </CardContent>
    </Card>
  );
}
