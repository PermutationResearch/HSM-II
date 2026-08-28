"use client";

import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyAgents } from "@/app/lib/hsm-queries";

// ── Types ──────────────────────────────────────────────────────────────────

type GoalRow = {
  id: string;
  company_id: string;
  parent_goal_id: string | null;
  title: string;
  description: string | null;
  status: string;
  created_at: string;
};

// ── Helpers ────────────────────────────────────────────────────────────────

function statusVariant(s: string): "default" | "secondary" | "destructive" | "outline" {
  if (s === "done" || s === "completed") return "default";
  if (s === "in_progress") return "secondary";
  if (s === "blocked" || s === "escalated") return "destructive";
  return "outline";
}

function useCompanyGoals(apiBase: string, companyId: string | null) {
  return useQuery<GoalRow[]>({
    queryKey: ["hsm", "goals", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/goals`);
      const j = (await r.json().catch(() => ({}))) as { goals?: GoalRow[]; error?: string };
      if (!r.ok) throw new Error(j.error ?? `goals ${r.status}`);
      return j.goals ?? [];
    },
    enabled: !!companyId,
    refetchInterval: 15_000,
  });
}

function useCreateGoal(apiBase: string, companyId: string | null) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (title: string) => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/goals`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ title }),
      });
      const j = (await r.json().catch(() => ({}))) as { goal?: GoalRow; error?: string };
      if (!r.ok) throw new Error(j.error ?? `create goal ${r.status}`);
      return j.goal;
    },
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["hsm", "goals", apiBase, companyId] });
    },
  });
}

function usePatchGoal(apiBase: string, companyId: string | null) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ goalId, status }: { goalId: string; status: string }) => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/goals/${goalId}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ status }),
      });
      if (!r.ok) {
        const j = (await r.json().catch(() => ({}))) as { error?: string };
        throw new Error(j.error ?? `patch goal ${r.status}`);
      }
    },
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["hsm", "goals", apiBase, companyId] });
    },
  });
}

// ── Page ──────────────────────────────────────────────────────────────────

export default function IntelligencePage() {
  const { apiBase, companyId } = useWorkspace();

  const { data: goals = [], isLoading: goalsLoading, error: goalsError } = useCompanyGoals(apiBase, companyId);
  const { data: agents = [], isLoading: agentsLoading } = useCompanyAgents(apiBase, companyId);

  const createGoal = useCreateGoal(apiBase, companyId);
  const patchGoal = usePatchGoal(apiBase, companyId);

  const [newGoalTitle, setNewGoalTitle] = useState("");

  // Derive capabilities from agent capabilities fields
  const capabilityEntries = agents.flatMap((a) => {
    const caps = (a.capabilities ?? "")
      .split(/[,\n]/)
      .map((c: string) => c.trim())
      .filter(Boolean);
    return caps.map((cap: string) => ({ agent: a.name, capability: cap, role: a.role }));
  });

  // Treat agents as DRIs — each agent "owns" their role domain
  const driEntries = agents.filter((a) => a.status !== "terminated");

  // Stats
  const openGoals = goals.filter((g) => g.status === "open" || g.status === "in_progress");
  const doneGoals = goals.filter((g) => g.status === "done" || g.status === "completed");
  const activeAgents = agents.filter((a) => a.status === "active");

  const stats = [
    { label: "Open goals", value: openGoals.length },
    { label: "Done goals", value: doneGoals.length },
    { label: "Total goals", value: goals.length },
    { label: "Capabilities", value: capabilityEntries.length },
    { label: "DRIs", value: driEntries.length },
    { label: "Active agents", value: activeAgents.length },
  ];

  if (!companyId) {
    return <p className="pc-page-desc">Select a company in the header.</p>;
  }

  return (
    <div className="space-y-6">
      {/* Header */}
      <div>
        <p className="pc-page-eyebrow">Runtime</p>
        <h1 className="pc-page-title">Intelligence Layer</h1>
        <p className="pc-page-desc">
          Goals, capabilities, and DRI registry — derived from Company OS agents and goals.
        </p>
      </div>

      {/* Stats */}
      <div className="grid grid-cols-3 gap-3 sm:grid-cols-6">
        {(goalsLoading || agentsLoading)
          ? Array.from({ length: 6 }).map((_, i) => <Skeleton key={i} className="h-16 rounded-lg" />)
          : stats.map((s) => (
              <Card key={s.label} className="pc-panel border-admin-border">
                <CardContent className="px-3 py-3">
                  <p className="font-mono text-2xl tabular-nums text-foreground">{s.value}</p>
                  <p className="mt-0.5 text-[11px] text-muted-foreground">{s.label}</p>
                </CardContent>
              </Card>
            ))}
      </div>

      {/* Goals */}
      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <CardTitle className="text-base">Goals</CardTitle>
          <CardDescription>Company objectives — auto-routed via agent DRI registry</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3 p-0">
          <div className="flex gap-2 px-4 pb-2 pt-1">
            <Input
              className="h-8 border-admin-border bg-black/20 font-mono text-xs"
              placeholder="New goal title…"
              value={newGoalTitle}
              onChange={(e) => setNewGoalTitle(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && newGoalTitle.trim()) {
                  createGoal.mutate(newGoalTitle.trim());
                  setNewGoalTitle("");
                }
              }}
            />
            <Button
              size="sm"
              variant="outline"
              className="shrink-0 border-admin-border text-xs"
              disabled={!newGoalTitle.trim() || createGoal.isPending}
              onClick={() => {
                if (newGoalTitle.trim()) {
                  createGoal.mutate(newGoalTitle.trim());
                  setNewGoalTitle("");
                }
              }}
            >
              {createGoal.isPending ? "…" : "Add"}
            </Button>
          </div>

          {goalsError ? (
            <p className="px-4 pb-3 text-xs text-destructive">
              {goalsError instanceof Error ? goalsError.message : "Failed to load goals"}
            </p>
          ) : null}

          <ScrollArea className="h-[min(40vh,320px)]">
            <div className="min-w-[480px]">
              <div className="pc-table-header grid-cols-[1fr_100px_80px]">
                <span>Title</span>
                <span>Status</span>
                <span>Action</span>
              </div>
              {goalsLoading
                ? Array.from({ length: 5 }).map((_, i) => (
                    <div key={i} className="flex gap-2 border-b border-admin-border px-4 py-3">
                      <Skeleton className="h-4 flex-1" />
                      <Skeleton className="h-4 w-20" />
                    </div>
                  ))
                : goals.length === 0
                  ? <p className="px-4 py-6 text-sm text-muted-foreground">No goals yet. Create one above.</p>
                  : goals.map((g) => (
                      <div key={g.id} className="pc-table-row grid grid-cols-[1fr_100px_80px] gap-2 items-center">
                        <span className="truncate text-xs text-foreground">{g.title}</span>
                        <span>
                          <Badge variant={statusVariant(g.status)} className="font-mono text-[10px]">
                            {g.status}
                          </Badge>
                        </span>
                        <span>
                          {g.status !== "done" && g.status !== "completed" && g.status !== "cancelled" ? (
                            <button
                              className="rounded border border-admin-border px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground hover:bg-white/5 hover:text-foreground disabled:opacity-40"
                              disabled={patchGoal.isPending}
                              onClick={() => patchGoal.mutate({ goalId: g.id, status: "done" })}
                            >
                              {patchGoal.isPending ? "…" : "Done"}
                            </button>
                          ) : null}
                        </span>
                      </div>
                    ))}
            </div>
          </ScrollArea>
        </CardContent>
      </Card>

      <div className="grid gap-4 md:grid-cols-2">
        {/* Capabilities — derived from agents */}
        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-2">
            <CardTitle className="text-base">Capabilities</CardTitle>
            <CardDescription>Atomic primitives — parsed from agent capability declarations</CardDescription>
          </CardHeader>
          <CardContent className="p-0">
            <ScrollArea className="h-[min(40vh,280px)]">
              <div className="min-w-[300px]">
                <div className="pc-table-header grid-cols-[1fr_100px]">
                  <span>Capability</span>
                  <span>Owner agent</span>
                </div>
                {agentsLoading
                  ? Array.from({ length: 6 }).map((_, i) => (
                      <div key={i} className="flex gap-2 border-b border-admin-border px-4 py-3">
                        <Skeleton className="h-4 flex-1" />
                        <Skeleton className="h-4 w-16" />
                      </div>
                    ))
                  : capabilityEntries.length === 0
                    ? (
                        <p className="px-4 py-6 text-sm text-muted-foreground">
                          No capabilities registered.
                          <br />
                          <span className="text-[11px]">
                            Set agent capability fields in Agents → Edit.
                          </span>
                        </p>
                      )
                    : capabilityEntries.map((c, i) => (
                        <div key={i} className="pc-table-row grid grid-cols-[1fr_100px] gap-2 items-center">
                          <span className="truncate font-mono text-[11px] text-foreground">{c.capability}</span>
                          <span className="truncate font-mono text-[10px] text-admin-muted">{c.agent}</span>
                        </div>
                      ))}
              </div>
            </ScrollArea>
          </CardContent>
        </Card>

        {/* DRI Registry — agents by role */}
        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-2">
            <CardTitle className="text-base">DRI Registry</CardTitle>
            <CardDescription>Agents as domain owners — role defines authority scope</CardDescription>
          </CardHeader>
          <CardContent className="p-0">
            <ScrollArea className="h-[min(40vh,280px)]">
              <div className="min-w-[300px]">
                <div className="pc-table-header grid-cols-[1fr_1fr_80px]">
                  <span>Name</span>
                  <span>Role</span>
                  <span>Status</span>
                </div>
                {agentsLoading
                  ? Array.from({ length: 4 }).map((_, i) => (
                      <div key={i} className="flex gap-2 border-b border-admin-border px-4 py-3">
                        <Skeleton className="h-4 flex-1" />
                        <Skeleton className="h-4 w-24" />
                      </div>
                    ))
                  : driEntries.length === 0
                    ? <p className="px-4 py-6 text-sm text-muted-foreground">No agents in roster.</p>
                    : driEntries.map((a) => (
                        <div key={a.id} className="pc-table-row grid grid-cols-[1fr_1fr_80px] gap-2 items-center">
                          <span className="truncate font-mono text-[11px] text-primary">{a.name}</span>
                          <span className="truncate text-xs text-muted-foreground">{a.role}</span>
                          <Badge variant="outline" className="w-fit font-mono text-[9px] uppercase border-admin-border">
                            {a.status}
                          </Badge>
                        </div>
                      ))}
              </div>
            </ScrollArea>
          </CardContent>
        </Card>
      </div>
    </div>
  );
}
