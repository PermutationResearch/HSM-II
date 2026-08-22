"use client";

import { useMemo, useState } from "react";
import { useRouter } from "next/navigation";
import { AlertCircle, Archive, CheckCircle2, Circle, Compass, GitBranch, Hammer, Sparkles } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Skeleton } from "@/app/components/ui/skeleton";
import { capabilityRefsFromTask } from "@/app/components/TaskListPanel";
import { WorkflowAuthoringPreview } from "@/app/components/workspace/WorkflowAuthoringPreview";
import { WorkflowDefinitionCatalog } from "@/app/components/workspace/WorkflowDefinitionCatalog";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import type { HsmTaskRow } from "@/app/lib/hsm-api-types";
import { buildIssueSpecFromPlan, buildIssueTitleFromPlan, isDoneTask, isPlanTask } from "@/app/lib/workspace-issue";
import { useCompanyTasks } from "@/app/lib/hsm-queries";
import { cn } from "@/app/lib/utils";

type WorkflowKind = "explore_plan_build" | "workflow" | "explore" | "plan";
type WorkflowStatus = "needs_attention" | "ready_to_build" | "active" | "queued" | "done";

type StageTone = "violet" | "sky" | "emerald" | "amber";

type StageInfo = {
  label: string;
  tone: StageTone;
};

type WorkflowTask = HsmTaskRow & {
  workflowKind: WorkflowKind;
  stages: StageInfo[];
  variableCount: number;
  status: WorkflowStatus;
  nextLabel: string;
};

const STAGE_CHIPS = {
  explore_plan_build: [
    { label: "Explore", tone: "violet" },
    { label: "Plan", tone: "sky" },
    { label: "Build", tone: "emerald" },
  ],
  workflow: [{ label: "Multi-stage", tone: "amber" }],
  explore: [{ label: "Explore", tone: "violet" }],
  plan: [
    { label: "Plan", tone: "sky" },
    { label: "Build", tone: "emerald" },
  ],
} satisfies Record<WorkflowKind, StageInfo[]>;

const FILTER_OPTIONS = [
  { value: "active", label: "Active" },
  { value: "all", label: "All" },
  { value: "done", label: "Done" },
] as const;

type FilterValue = (typeof FILTER_OPTIONS)[number]["value"];

function detectWorkflowKind(task: HsmTaskRow): WorkflowKind | null {
  const refs = capabilityRefsFromTask(task);
  if (refs.some((c) => c.kind === "mode" && c.ref === "pipeline:explore_plan_build")) {
    return "explore_plan_build";
  }
  if (refs.some((c) => c.kind === "mode" && c.ref === "pipeline:workflow")) {
    return "workflow";
  }
  if (refs.some((c) => c.kind === "mode" && c.ref === "explore")) {
    return "explore";
  }
  if (refs.some((c) => c.kind === "mode" && c.ref === "plan")) {
    return "plan";
  }
  return null;
}

function countVariables(task: HsmTaskRow): number {
  return capabilityRefsFromTask(task).filter((c) => c.kind !== "mode").length;
}

function isCancelledTask(task: Pick<HsmTaskRow, "state">): boolean {
  return /cancel/i.test(task.state);
}

function isTaskBlocked(task: Pick<HsmTaskRow, "state" | "run">): boolean {
  const tail = (task.run?.log_tail ?? "").trim();
  return /block/i.test(task.state) || /failed|error|no tool calls|unavailable|max turns/i.test(tail);
}

function isTaskActive(task: Pick<HsmTaskRow, "state" | "checked_out_by">): boolean {
  return !!task.checked_out_by || /progress|doing|active|running/i.test(task.state);
}

function deriveWorkflowStatus(task: HsmTaskRow, kind: WorkflowKind): WorkflowStatus {
  if (isCancelledTask(task)) {
    return "done";
  }
  if (kind === "plan" && isPlanTask(task) && isDoneTask({ state: task.state })) {
    return "ready_to_build";
  }
  if (isDoneTask(task)) {
    return "done";
  }
  if (task.requires_human || isTaskBlocked(task)) {
    return "needs_attention";
  }
  if (isTaskActive(task)) {
    return "active";
  }
  return "queued";
}

function workflowNextLabel(task: HsmTaskRow, kind: WorkflowKind, status: WorkflowStatus): string {
  if (status === "needs_attention") return "Needs review";
  if (status === "ready_to_build") return "Ready to build";
  if (status === "done") return "Completed";
  if (kind === "explore") return "Research in progress";
  if (kind === "plan") return "Define the build";
  if (kind === "explore_plan_build") return "Move to next stage";
  return "Manage sequence";
}

function toWorkflowTask(task: HsmTaskRow): WorkflowTask | null {
  const workflowKind = detectWorkflowKind(task);
  if (!workflowKind) return null;
  const status = deriveWorkflowStatus(task, workflowKind);
  return {
    ...task,
    workflowKind,
    stages: STAGE_CHIPS[workflowKind],
    variableCount: countVariables(task),
    status,
    nextLabel: workflowNextLabel(task, workflowKind, status),
  };
}

function stageChipClass(tone: StageTone): string {
  if (tone === "violet") return "border-violet-500/30 bg-violet-500/10 text-violet-700 dark:text-violet-300";
  if (tone === "sky") return "border-sky-500/30 bg-sky-500/10 text-sky-700 dark:text-sky-300";
  if (tone === "emerald") return "border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300";
  return "border-amber-500/30 bg-amber-500/10 text-amber-700 dark:text-amber-300";
}

function WorkflowStatusBadge({ status }: { status: WorkflowStatus }) {
  if (status === "done") {
    return (
      <span className="inline-flex items-center gap-1 text-[11px] font-medium text-emerald-600 dark:text-emerald-400">
        <CheckCircle2 className="size-3.5" />
        Done
      </span>
    );
  }
  if (status === "needs_attention") {
    return (
      <span className="inline-flex items-center gap-1 text-[11px] font-medium text-amber-700 dark:text-amber-400">
        <AlertCircle className="size-3.5" />
        Needs attention
      </span>
    );
  }
  if (status === "ready_to_build") {
    return (
      <span className="inline-flex items-center gap-1 text-[11px] font-medium text-sky-700 dark:text-sky-300">
        <Hammer className="size-3.5" />
        Ready to build
      </span>
    );
  }
  if (status === "active") {
    return (
      <span className="inline-flex items-center gap-1 text-[11px] font-medium text-blue-700 dark:text-blue-300">
        <span className="relative flex size-3 items-center justify-center">
          <span className="absolute inline-flex size-2.5 animate-ping rounded-full bg-blue-500/55" />
          <span className="relative inline-flex size-2 rounded-full bg-blue-500" />
        </span>
        Active
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1 text-[11px] font-medium text-muted-foreground">
      <Circle className="size-3.5" />
      Queued
    </span>
  );
}

function WorkflowCard({
  task,
  apiBase,
  companyId,
  onRefresh,
}: {
  task: WorkflowTask;
  apiBase: string;
  companyId: string;
  onRefresh: () => void;
}) {
  const router = useRouter();
  const [archiving, setArchiving] = useState(false);
  const [building, setBuilding] = useState(false);

  async function handleArchive() {
    if (!confirm(`Archive workflow "${task.title}"?`)) return;
    setArchiving(true);
    try {
      await fetch(`${apiBase}/api/company/companies/${companyId}/tasks/${task.id}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ state: "cancelled" }),
      });
      onRefresh();
    } finally {
      setArchiving(false);
    }
  }

  async function handleBuildFromPlan() {
    setBuilding(true);
    try {
      await fetch(`${apiBase}/api/company/companies/${companyId}/tasks`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          title: buildIssueTitleFromPlan(task.title),
          specification: buildIssueSpecFromPlan(task.specification),
          parent_task_id: task.id,
        }),
      });
      onRefresh();
      router.push("/workspace/issues");
    } finally {
      setBuilding(false);
    }
  }

  const canBuild = task.status === "ready_to_build" && task.workflowKind === "plan";

  return (
    <div className="pc-panel flex flex-col gap-4 p-4">
      <div className="flex items-start gap-3">
        <div className="rounded-xl border border-admin-border bg-muted/40 p-2">
          {task.workflowKind === "explore" || task.workflowKind === "explore_plan_build" ? (
            <Compass className="size-4 text-violet-600 dark:text-violet-400" strokeWidth={1.7} />
          ) : task.workflowKind === "plan" ? (
            <Sparkles className="size-4 text-sky-600 dark:text-sky-400" strokeWidth={1.7} />
          ) : (
            <GitBranch className="size-4 text-amber-600 dark:text-amber-400" strokeWidth={1.7} />
          )}
        </div>
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium leading-snug text-foreground">{task.title}</p>
          <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
            <span>{task.owner_persona || "Unassigned lane"}</span>
            {task.checked_out_by ? <span>Checked out by {task.checked_out_by}</span> : null}
            {task.variableCount > 0 ? <span>{task.variableCount} workflow inputs</span> : null}
          </div>
        </div>
        <WorkflowStatusBadge status={task.status} />
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        {task.stages.map((stage, index) => (
          <div key={`${task.id}-${stage.label}`} className="flex items-center gap-1.5">
            <span
              className={cn(
                "inline-flex items-center rounded-full border px-2.5 py-1 font-mono text-[10px] uppercase tracking-[0.08em]",
                stageChipClass(stage.tone),
              )}
            >
              {stage.label}
            </span>
            {index < task.stages.length - 1 ? (
              <span className="text-xs text-muted-foreground">→</span>
            ) : null}
          </div>
        ))}
      </div>

      <div className="rounded-xl border border-admin-border bg-muted/30 px-3 py-2 text-sm text-muted-foreground">
        {task.nextLabel}
      </div>

      <div className="flex flex-wrap items-center gap-2 border-t border-admin-border pt-3">
        <Button
          type="button"
          size="sm"
          variant="outline"
          className="h-8"
          onClick={() => router.push(`/workspace/issues?ids=${task.id}`)}
        >
          Open task
        </Button>
        {canBuild ? (
          <Button
            type="button"
            size="sm"
            className="h-8"
            disabled={building}
            onClick={() => void handleBuildFromPlan()}
          >
            {building ? "Building..." : "Build from plan"}
          </Button>
        ) : null}
        {task.status !== "done" ? (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={archiving}
            className="ml-auto h-8 text-muted-foreground"
            onClick={() => void handleArchive()}
          >
            <Archive className="size-3.5" />
            Archive
          </Button>
        ) : null}
      </div>
    </div>
  );
}

function SummaryCard({ label, value, hint }: { label: string; value: number; hint: string }) {
  return (
    <div className="pc-panel p-4">
      <p className="pc-page-eyebrow">{label}</p>
      <p className="mt-2 text-2xl font-medium text-foreground">{value}</p>
      <p className="mt-1 text-sm text-muted-foreground">{hint}</p>
    </div>
  );
}

export default function WorkflowsPage() {
  const { apiBase, companyId, companies } = useWorkspace();
  const companySlug = companies.find((company) => company.id === companyId)?.slug;
  const { data: tasksRaw = [], isLoading, refetch } = useCompanyTasks(apiBase, companyId);
  const [filter, setFilter] = useState<FilterValue>("active");

  const workflows = useMemo(() => {
    return tasksRaw
      .map(toWorkflowTask)
      .filter((task): task is WorkflowTask => task !== null)
      .sort((a, b) => (b.priority ?? 0) - (a.priority ?? 0));
  }, [tasksRaw]);

  const filtered = useMemo(() => {
    if (filter === "done") {
      return workflows.filter((task) => task.status === "done");
    }
    if (filter === "active") {
      return workflows.filter((task) => task.status !== "done");
    }
    return workflows;
  }, [filter, workflows]);

  const lanes = useMemo(() => {
    const needsAttention = filtered.filter((task) => task.status === "needs_attention");
    const readyToBuild = filtered.filter((task) => task.status === "ready_to_build");
    const active = filtered.filter((task) => task.status === "active" || task.status === "queued");
    const done = filtered.filter((task) => task.status === "done");
    return [
      {
        key: "attention",
        title: "Needs attention",
        description: "Blocked work or workflow steps waiting on human input.",
        items: needsAttention,
      },
      {
        key: "build",
        title: "Ready for build",
        description: "Completed plans you can turn into implementation work now.",
        items: readyToBuild,
      },
      {
        key: "active",
        title: "In motion",
        description: "Explore, plan, or multi-stage workflow work that is still moving.",
        items: active,
      },
      {
        key: "done",
        title: "Completed",
        description: "Finished or archived workflow work.",
        items: done,
      },
    ].filter((lane) => lane.items.length > 0);
  }, [filtered]);

  const counts = useMemo(() => {
    const needsAttention = workflows.filter((task) => task.status === "needs_attention").length;
    const readyToBuild = workflows.filter((task) => task.status === "ready_to_build").length;
    const active = workflows.filter((task) => task.status === "active" || task.status === "queued").length;
    const done = workflows.filter((task) => task.status === "done").length;
    return { needsAttention, readyToBuild, active, done };
  }, [workflows]);

  if (!companyId) {
    return <div className="flex h-64 items-center justify-center text-sm text-muted-foreground">No company selected.</div>;
  }
  if (!companySlug) {
    return <div className="flex h-64 items-center justify-center text-sm text-muted-foreground">Company scope is unavailable; workflow links are paused.</div>;
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="max-w-2xl">
          <p className="pc-page-eyebrow">Workflow control</p>
          <h1 className="pc-page-title">Workflows</h1>
          <p className="pc-page-desc">
            Manage multi-step work from here. Explore gathers facts, Plan defines the approach, and completed plans can
            move into Build without hunting through the general task list.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {FILTER_OPTIONS.map((option) => (
            <Button
              key={option.value}
              type="button"
              size="sm"
              variant={filter === option.value ? "default" : "outline"}
              onClick={() => setFilter(option.value)}
            >
              {option.label}
            </Button>
          ))}
        </div>
      </div>

      <WorkflowAuthoringPreview apiBase={apiBase} companyId={companyId} />

      <WorkflowDefinitionCatalog apiBase={apiBase} companyId={companyId} companySlug={companySlug} />

      <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-4">
        <SummaryCard label="Needs attention" value={counts.needsAttention} hint="Blocked or waiting on a person." />
        <SummaryCard label="Ready for build" value={counts.readyToBuild} hint="Plans that can spawn implementation." />
        <SummaryCard label="In motion" value={counts.active} hint="Workflow work still moving through stages." />
        <SummaryCard label="Completed" value={counts.done} hint="Finished or archived workflow work." />
      </div>

      <div className="pc-panel p-4">
        <div className="grid gap-4 md:grid-cols-3">
          <div>
            <p className="pc-page-eyebrow">1. Explore</p>
            <p className="mt-2 text-sm text-foreground">Use for research, discovery, and gathering the facts before committing to a solution.</p>
          </div>
          <div>
            <p className="pc-page-eyebrow">2. Plan</p>
            <p className="mt-2 text-sm text-foreground">Turn findings into a concrete approach, sequence, and scope for implementation.</p>
          </div>
          <div>
            <p className="pc-page-eyebrow">3. Build</p>
            <p className="mt-2 text-sm text-foreground">Once a plan is done, create the build issue directly from here and hand execution off.</p>
          </div>
        </div>
      </div>

      {isLoading ? (
        <div className="grid gap-3 lg:grid-cols-2">
          {Array.from({ length: 4 }).map((_, index) => (
            <Skeleton key={index} className="h-48 rounded-xl border border-admin-border bg-card" />
          ))}
        </div>
      ) : lanes.length === 0 ? (
        <div className="pc-panel flex flex-col items-start gap-4 p-6">
          <div>
            <p className="text-sm font-medium text-foreground">No workflows yet</p>
            <p className="mt-1 text-sm text-muted-foreground">
              Create an `Explore`, `Plan`, or `Workflow` issue from the Issues page and it will show up here with the right stage lane.
            </p>
          </div>
          <Badge variant="outline" className="font-mono text-[10px] uppercase tracking-[0.08em]">
            Issues → New issue → Explore / Plan / Workflow
          </Badge>
        </div>
      ) : (
        <div className="space-y-8">
          {lanes.map((lane) => (
            <section key={lane.key} className="space-y-3">
              <div className="flex items-end justify-between gap-4">
                <div>
                  <p className="pc-page-eyebrow">{lane.title}</p>
                  <p className="mt-1 text-sm text-muted-foreground">{lane.description}</p>
                </div>
                <p className="text-sm text-muted-foreground">{lane.items.length}</p>
              </div>
              <div className="grid gap-3 lg:grid-cols-2 2xl:grid-cols-3">
                {lane.items.map((task) => (
                  <WorkflowCard
                    key={task.id}
                    task={task}
                    apiBase={apiBase}
                    companyId={companyId}
                    onRefresh={() => void refetch()}
                  />
                ))}
              </div>
            </section>
          ))}
        </div>
      )}
    </div>
  );
}
