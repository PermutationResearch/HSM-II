"use client";

import Link from "next/link";
import { useMutation } from "@tanstack/react-query";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { TabsContent } from "@/app/components/ui/tabs";
import type { HsmGoalRow } from "@/app/lib/hsm-api-types";
import { isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

function statusBadgeVariant(status: string): "default" | "secondary" | "destructive" | "outline" {
  const value = status.toLowerCase();
  if (value === "done" || value === "closed" || value === "completed") return "default";
  if (value === "active" || value === "open" || value === "in_progress") return "secondary";
  if (value === "blocked" || value === "escalated" || value === "cancelled") return "destructive";
  return "outline";
}

function goalIsTerminal(status: string): boolean {
  const value = status.toLowerCase();
  return value === "done" || value === "closed" || value === "completed" || value === "cancelled";
}

function CompleteGoalButton({ apiBase, companyId, goalId, onDone }: { apiBase: string; companyId: string; goalId: string; onDone: () => void }) {
  const mutation = useMutation({
    mutationFn: async () => {
      const response = await fetch(`${apiBase}/api/company/companies/${companyId}/goals/${goalId}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ status: "completed" }),
      });
      const raw: JsonValue = await response.json().catch(() => ({}));
      const value = isRecordValue(raw) ? raw : {};
      if (!response.ok) throw new Error(isStringValue(value.error) ? value.error : `${response.status}`);
    },
    onSuccess: onDone,
  });
  return <Button size="sm" variant="ghost" className="h-6 px-2 text-[10px]" disabled={mutation.isPending} onClick={() => mutation.mutate()}>{mutation.isPending ? "…" : "Complete"}</Button>;
}

type IntelligenceGoalsTabProps = {
  apiBase: string;
  companyId: string;
  goals: HsmGoalRow[];
  loading: boolean;
  error: string | null;
  newGoalTitle: string;
  creating: boolean;
  onTitleChange: (title: string) => void;
  onCreate: () => void;
  onRefresh: () => void;
};

export function IntelligenceGoalsTab({ apiBase, companyId, goals, loading, error, newGoalTitle, creating, onTitleChange, onCreate, onRefresh }: IntelligenceGoalsTabProps) {
  return (
    <TabsContent value="goals" className="pt-2">
      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2"><div className="flex flex-wrap items-center justify-between gap-2"><div><CardTitle className="text-base">Goals</CardTitle><CardDescription>Track objectives and link them to tasks</CardDescription></div><Button asChild size="sm" variant="ghost" className="h-7 text-[11px] text-[#79b8ff]"><Link href="/workspace/issues">Open tasks →</Link></Button></div></CardHeader>
        <CardContent className="space-y-3 p-0">
          <div className="flex gap-2 px-4 pb-2 pt-1">
            <Input className="h-8 border-admin-border bg-black/20 font-mono text-xs" placeholder="New goal title…" value={newGoalTitle} onChange={(event) => onTitleChange(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter" && newGoalTitle.trim()) onCreate(); }} />
            <Button size="sm" variant="outline" className="shrink-0 border-admin-border text-xs" disabled={!newGoalTitle.trim() || creating} onClick={onCreate}>{creating ? "…" : "Add"}</Button>
          </div>
          {error ? <p className="px-4 pb-3 text-xs text-destructive">{error}</p> : null}
          <ScrollArea className="h-[min(48vh,420px)]"><div className="min-w-[400px]">
            <div className="pc-table-header grid-cols-[1fr_100px_80px]"><span>Title</span><span>Status</span><span>Action</span></div>
            {loading ? Array.from({ length: 5 }).map((_, index) => <div key={index} className="flex gap-2 border-b border-admin-border px-4 py-3"><Skeleton className="h-4 flex-1" /><Skeleton className="h-4 w-20" /></div>)
              : goals.length === 0 ? <p className="px-4 py-6 text-sm text-muted-foreground">No goals yet. Create one above.</p>
                : goals.map((goal) => <div key={goal.id} className="pc-table-row grid grid-cols-[1fr_100px_80px] gap-2"><span className="truncate text-xs text-foreground">{goal.title}</span><span><Badge variant={statusBadgeVariant(goal.status)} className="text-[10px]">{goal.status}</Badge></span><span>{!goalIsTerminal(goal.status) ? <CompleteGoalButton apiBase={apiBase} companyId={companyId} goalId={goal.id} onDone={onRefresh} /> : null}</span></div>)}
          </div></ScrollArea>
        </CardContent>
      </Card>
    </TabsContent>
  );
}
