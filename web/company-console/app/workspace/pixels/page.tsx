"use client";

import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { AlertTriangle, Bot, CheckCircle2, GitBranch, ShieldCheck, Sparkles } from "lucide-react";
import { CompanyPixelOfficeCanvas } from "@/app/components/workspace/CompanyPixelOfficeCanvas";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { buildAgentPixelScene, type AgentPixelLaneId } from "@/app/lib/agent-pixels";
import { useCompanyAgents, useCompanyTasks } from "@/app/lib/hsm-queries";
import { cn } from "@/app/lib/utils";

const DISPLAY_LANES: AgentPixelLaneId[] = ["ready", "running", "waiting_approval", "blocked", "learning"];

function laneTone(lane: AgentPixelLaneId): string {
  if (lane === "waiting_approval") return "border-amber-300/35 bg-amber-300/10 text-amber-100";
  if (lane === "blocked") return "border-red-400/35 bg-red-400/10 text-red-100";
  if (lane === "running") return "border-sky-300/35 bg-sky-300/10 text-sky-100";
  if (lane === "learning") return "border-emerald-300/35 bg-emerald-300/10 text-emerald-100";
  return "border-white/15 bg-white/[0.04] text-white/75";
}

function receiptTone(status: string): string {
  if (status === "live") return "border-emerald-400/30 bg-emerald-400/10 text-emerald-100";
  if (status === "derived") return "border-sky-300/30 bg-sky-300/10 text-sky-100";
  return "border-white/15 bg-white/5 text-white/60";
}

export default function AgentPixelsPage() {
  const [mounted, setMounted] = useState(false);
  const { apiBase, companyId } = useWorkspace();
  const { data: agents = [], isLoading: agentsLoading, error: agentsError } = useCompanyAgents(apiBase, companyId);
  const { data: tasks = [], isLoading: tasksLoading, error: tasksError } = useCompanyTasks(apiBase, companyId);
  const [selectedLane, setSelectedLane] = useState<AgentPixelLaneId>("running");

  const scene = useMemo(() => buildAgentPixelScene({ agents, tasks }), [agents, tasks]);
  const selectedLaneDef = scene.lanes.find((lane) => lane.id === selectedLane) ?? scene.lanes[0];
  const selectedTasks = scene.tasks.filter((task) => task.lane === selectedLane);
  const loading = agentsLoading || tasksLoading;
  const error = agentsError ?? tasksError;

  useEffect(() => {
    setMounted(true);
  }, []);

  if (!mounted) {
    return (
      <main className="space-y-5" data-testid="agent-pixels">
        <section className="rounded-lg border border-admin-border bg-admin-card/70 p-5">
          <p className="pc-page-eyebrow">Company OS camera</p>
          <h1 className="pc-page-title">Agent Pixels</h1>
          <p className="pc-page-desc">
            Loading the pixel operations floor.
          </p>
        </section>
      </main>
    );
  }

  return (
    <main className="space-y-5" data-testid="agent-pixels">
      <section className="rounded-lg border border-admin-border bg-admin-card/70 p-5">
        <div className="flex flex-col gap-4 lg:flex-row lg:items-start lg:justify-between">
          <div className="max-w-3xl">
            <p className="pc-page-eyebrow">Company OS camera</p>
            <h1 className="pc-page-title">Agent Pixels</h1>
            <p className="pc-page-desc">
              A real canvas pixel-office camera for Company OS: agents, Beads task ledger state, policy/security
              lanes, reputation routing, and proof receipts without reducing the floor to rectangles.
            </p>
          </div>
          <div className="grid grid-cols-3 gap-2 text-center font-mono text-[10px] uppercase text-muted-foreground">
            <div className="rounded-md border border-admin-border bg-black/20 px-3 py-2">
              <span className="block text-lg text-foreground">{scene.summary.agents}</span>
              agents
            </div>
            <div className="rounded-md border border-admin-border bg-black/20 px-3 py-2">
              <span className="block text-lg text-foreground">{scene.summary.running}</span>
              running
            </div>
            <div className="rounded-md border border-admin-border bg-black/20 px-3 py-2">
              <span className="block text-lg text-foreground">{scene.summary.waitingApproval}</span>
              approval
            </div>
          </div>
        </div>
        {!companyId ? (
          <p className="mt-4 rounded-md border border-amber-300/40 bg-amber-100/60 px-3 py-2 text-sm text-amber-900 dark:bg-amber-300/10 dark:text-amber-100">
            Select a company to load live Agent Pixels data.
          </p>
        ) : null}
        {error ? (
          <p className="mt-4 rounded-md border border-red-400/40 bg-red-100/60 px-3 py-2 text-sm text-red-900 dark:bg-red-400/10 dark:text-red-100">
            Agent Pixels is showing the safe fallback scene because Company OS data failed to load:{" "}
            {error instanceof Error ? error.message : String(error)}
          </p>
        ) : null}
      </section>

      <section className="grid gap-4 min-[1900px]:grid-cols-[minmax(920px,1.45fr)_minmax(360px,0.55fr)]">
        <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4 shadow-[0_18px_60px_rgba(0,0,0,.2)]">
          <div className="mb-3 flex flex-wrap items-center justify-between gap-3">
            <div>
              <h2 className="text-base font-semibold text-foreground">Pixel operations floor</h2>
              <p className="mt-1 text-sm text-muted-foreground">
                Live office camera with agent positions, task markers, approval lanes, blocked work, and proof signals.
              </p>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <span className="rounded border border-admin-border bg-background/60 px-2 py-1 font-mono text-[10px] uppercase text-muted-foreground">
                {loading ? "loading camera" : "live camera"}
              </span>
              <span className="rounded border border-emerald-400/35 bg-emerald-100/70 px-2 py-1 font-mono text-[10px] uppercase text-emerald-900 dark:bg-emerald-300/10 dark:text-emerald-100">
                {scene.summary.agents} agents
              </span>
              <span className="rounded border border-sky-400/35 bg-sky-100/70 px-2 py-1 font-mono text-[10px] uppercase text-sky-900 dark:bg-sky-300/10 dark:text-sky-100">
                {scene.summary.tasks} tasks
              </span>
            </div>
          </div>

          <CompanyPixelOfficeCanvas
            scene={scene}
            selectedLane={selectedLane}
            loading={loading}
            onSelectLane={setSelectedLane}
          />
        </div>

        <aside className="grid gap-4 lg:grid-cols-2 min-[1900px]:block min-[1900px]:space-y-4">
          <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4">
            <h2 className="text-base font-semibold text-foreground">{selectedLaneDef.label}</h2>
            <p className="mt-1 text-sm text-muted-foreground">{selectedLaneDef.plain}</p>
            <div className="mt-3 flex flex-wrap gap-2">
              {DISPLAY_LANES.map((lane) => (
                <button
                  key={lane}
                  type="button"
                  className={cn(
                    "rounded border px-2 py-1 font-mono text-[10px] uppercase",
                    laneTone(lane),
                    selectedLane === lane ? "ring-1 ring-white/40" : "",
                  )}
                  onClick={() => setSelectedLane(lane)}
                >
                  {lane}
                </button>
              ))}
            </div>
          </div>

          <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4" data-testid="agent-pixels-proof-panel">
            <div className="flex items-center gap-2">
              <ShieldCheck className="size-4 text-primary" strokeWidth={1.6} />
              <h2 className="text-base font-semibold text-foreground">Receipts made visible</h2>
            </div>
            <div className="mt-3 space-y-2">
              {scene.receipts.map((receipt) => (
                <div key={receipt.id} className={cn("rounded-md border p-3", receiptTone(receipt.status))}>
                  <div className="flex items-center justify-between gap-2">
                    <p className="text-sm font-medium">{receipt.label}</p>
                    <span className="font-mono text-[9px] uppercase">{receipt.status}</span>
                  </div>
                  <p className="mt-1 text-[11px] opacity-80">{receipt.detail}</p>
                </div>
              ))}
            </div>
          </div>

          <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4">
            <div className="flex items-center gap-2">
              <GitBranch className="size-4 text-primary" strokeWidth={1.6} />
              <h2 className="text-base font-semibold text-foreground">Lane task ledger</h2>
            </div>
            <div className="mt-3 max-h-[300px] space-y-2 overflow-auto pr-1">
              {selectedTasks.length === 0 ? (
                <p className="text-sm text-muted-foreground">No Beads/tasks in this lane yet.</p>
              ) : (
                selectedTasks.slice(0, 12).map((task) => (
                  <div key={task.id} className="rounded-md border border-admin-border bg-black/20 p-3">
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0">
                        <p className="truncate text-sm font-medium text-foreground">{task.title}</p>
                        <p className="mt-1 font-mono text-[10px] text-muted-foreground">
                          {task.beadsRef} - {task.owner}
                        </p>
                      </div>
                      {task.proof === "attached" ? (
                        <CheckCircle2 className="size-4 shrink-0 text-emerald-300" />
                      ) : task.proof === "partial" ? (
                        <Sparkles className="size-4 shrink-0 text-sky-300" />
                      ) : (
                        <AlertTriangle className="size-4 shrink-0 text-amber-300" />
                      )}
                    </div>
                  </div>
                ))
              )}
            </div>
            <div className="mt-4 flex flex-wrap gap-2 text-xs">
              <Link className="rounded-md border border-admin-border px-2 py-1 text-foreground hover:bg-white/5" href="/workspace/beads">
                Open Beads
              </Link>
              <Link className="rounded-md border border-admin-border px-2 py-1 text-foreground hover:bg-white/5" href="/workspace/approvals">
                Review approvals
              </Link>
              <Link className="rounded-md border border-admin-border px-2 py-1 text-foreground hover:bg-white/5" href="/workspace/agents">
                Agent roster
              </Link>
            </div>
          </div>

          <div className="rounded-lg border border-admin-border bg-admin-card/70 p-4">
            <div className="flex items-center gap-2">
              <Bot className="size-4 text-primary" strokeWidth={1.6} />
              <h2 className="text-base font-semibold text-foreground">Agent badges</h2>
            </div>
            <div className="mt-3 space-y-2">
              {scene.agents.slice(0, 8).map((agent) => (
                <div key={agent.id} className="rounded-md border border-admin-border bg-black/20 p-3">
                  <div className="flex items-center justify-between gap-2">
                    <p className="truncate text-sm font-medium text-foreground">{agent.name}</p>
                    <span className={cn("rounded border px-1.5 py-0.5 font-mono text-[9px] uppercase", laneTone(agent.lane))}>
                      {agent.lane}
                    </span>
                  </div>
                  <p className="mt-1 text-[11px] text-muted-foreground">{agent.role}</p>
                  <p className="mt-2 font-mono text-[10px] text-muted-foreground">
                    security {agent.security} - reputation {agent.reputation} - {agent.activeTaskCount} beads/tasks
                  </p>
                </div>
              ))}
            </div>
          </div>
        </aside>
      </section>
    </main>
  );
}
