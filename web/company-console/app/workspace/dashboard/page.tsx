"use client";

import Link from "next/link";
import { useMemo } from "react";
import { useRouter } from "next/navigation";
import {
  AlertTriangle,
  ArrowRight,
  BarChart3,
  Bot,
  CheckCircle2,
  CircleDollarSign,
  ClipboardList,
  GitBranch,
  ShieldCheck,
} from "lucide-react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyAgents, useCompanyOpsOverview, useCompanyTasks } from "@/app/lib/hsm-queries";
import type { HsmTaskRow } from "@/app/lib/hsm-api-types";
import { cn } from "@/app/lib/utils";
import { companyScopedRunHref } from "@/app/lib/company-scoped-routes";

function money(value: number | undefined): string {
  if (!Number.isFinite(value)) return "$0.00";
  return `$${(value ?? 0).toFixed(2)}`;
}

function taskNumber(task: HsmTaskRow): string {
  if (task.display_number != null) return `HSM-${task.display_number}`;
  return task.id.slice(0, 8);
}

function taskTone(task: HsmTaskRow): string {
  if (task.requires_human) return "border-amber-500/30 text-amber-700";
  if (task.state === "blocked") return "border-red-500/30 text-red-700";
  if (task.state === "in_progress") return "border-sky-500/30 text-sky-700";
  return "border-admin-border text-muted-foreground";
}

function isDoneState(state: string): boolean {
  return /done|complete|closed|cancelled/i.test(state);
}

function isRunningTask(task: HsmTaskRow): boolean {
  return /progress|doing|active/i.test(task.state) || !!task.checked_out_by || task.run?.status === "running";
}

function isBlockedTask(task: HsmTaskRow): boolean {
  return /block/i.test(task.state) || task.run?.status === "error";
}

function taskNeedsApproval(task: HsmTaskRow): boolean {
  return task.requires_human === true || task.decision_mode === "admin_required" || task.state === "waiting_admin";
}

function attentionActionLabel(task: HsmTaskRow): string {
  if (!task.run?.run_id) return taskNeedsApproval(task) || isBlockedTask(task) ? "Review task" : "Open task";
  if (taskNeedsApproval(task)) return "Review request";
  if (isBlockedTask(task)) return "Inspect run";
  if (isRunningTask(task)) return "Open activity";
  return "Open run";
}

function taskAttentionHref(task: HsmTaskRow): string {
  const id = encodeURIComponent(task.id);
  if (taskNeedsApproval(task)) return `/workspace/approvals?focus=${id}`;
  if (isBlockedTask(task)) return `/workspace/issues?filter=blocked&focus=${id}`;
  if (isRunningTask(task)) return `/workspace/issues?filter=in_progress&focus=${id}`;
  return `/workspace/issues?focus=${id}`;
}

type WorkGraphSegment = {
  label: string;
  count: number;
  href: string;
  className: string;
};

function WorkGraphBars({ title, segments }: { title: string; segments: WorkGraphSegment[] }) {
  const max = Math.max(1, ...segments.map((segment) => segment.count));
  return (
    <div>
      <p className="font-mono text-[10px] uppercase tracking-wide text-muted-foreground">{title}</p>
      <div className="mt-3 flex h-24 items-end gap-2">
        {segments.map((segment) => {
          const height = segment.count > 0 ? Math.max(10, Math.round((segment.count / max) * 100)) : 2;
          return (
            <Link
              key={segment.label}
              href={segment.href}
              title={`${segment.label}: ${segment.count}`}
              className="group flex min-w-0 flex-1 flex-col items-center gap-2"
            >
              <span className="flex h-5 items-center font-mono text-[11px] text-muted-foreground group-hover:text-foreground">
                {segment.count}
              </span>
              <span className="flex h-16 w-full items-end border-b border-admin-border">
                <span
                  className={cn("block w-full rounded-t-sm transition-opacity group-hover:opacity-80", segment.className)}
                  style={{ height: `${height}%` }}
                />
              </span>
              <span className="max-w-full truncate font-mono text-[10px] uppercase tracking-wide text-muted-foreground group-hover:text-foreground">
                {segment.label}
              </span>
            </Link>
          );
        })}
      </div>
    </div>
  );
}

export default function WorkspaceDashboardPage() {
  const router = useRouter();
  const {
    apiBase,
    companyId,
    companies,
    companiesError,
    healthStatus,
    healthLabel,
    healthDetail,
    healthRecoveryCommand,
    setPropertiesSelection,
  } = useWorkspace();
  const { data: agents = [] } = useCompanyAgents(apiBase, companyId);
  const { data: tasks = [] } = useCompanyTasks(apiBase, companyId);
  const { data: opsOverview } = useCompanyOpsOverview(apiBase, companyId);

  const activeCompany = companies.find((company) => company.id === companyId) ?? companies[0] ?? null;
  const companySlug = activeCompany?.slug;
  const taskSummary = useMemo(() => {
    const done = tasks.filter((task) => isDoneState(task.state));
    const open = tasks.filter((task) => !isDoneState(task.state));
    const needsHuman = tasks.filter((task) => taskNeedsApproval(task) && !isDoneState(task.state));
    const blocked = tasks.filter((task) => isBlockedTask(task) && !isDoneState(task.state));
    const running = tasks.filter((task) => isRunningTask(task) && !isDoneState(task.state));
    return { open, needsHuman, blocked, running, done };
  }, [tasks]);

  const attentionTasks = useMemo(() => {
    return [...taskSummary.needsHuman, ...taskSummary.blocked, ...taskSummary.running]
      .filter((task, index, all) => all.findIndex((candidate) => candidate.id === task.id) === index)
      .slice(0, 5);
  }, [taskSummary]);

  const openTask = (task: HsmTaskRow) => {
    setPropertiesSelection({ kind: "task", id: task.id, title: task.title });
    router.push(taskAttentionHref(task));
  };

  const healthOk = healthStatus === "ok";
  const statusGraph = useMemo<WorkGraphSegment[]>(
    () => [
      {
        label: "Approval",
        count: taskSummary.needsHuman.length,
        href: "/workspace/approvals",
        className: "bg-amber-400/80",
      },
      {
        label: "Blocked",
        count: taskSummary.blocked.length,
        href: "/workspace/issues?filter=blocked",
        className: "bg-red-400/75",
      },
      {
        label: "Running",
        count: taskSummary.running.length,
        href: "/workspace/issues?filter=in_progress",
        className: "bg-sky-400/75",
      },
      {
        label: "Open",
        count: taskSummary.open.length,
        href: "/workspace/issues?filter=open",
        className: "bg-muted-foreground/55",
      },
      {
        label: "Done",
        count: taskSummary.done.length,
        href: "/workspace/issues?filter=completed",
        className: "bg-emerald-400/70",
      },
    ],
    [taskSummary],
  );
  const priorityGraph = useMemo<WorkGraphSegment[]>(() => {
    const counts = [0, 0, 0, 0];
    for (const task of tasks) {
      const priority = Math.min(3, Math.max(0, task.priority ?? 1));
      counts[priority] += 1;
    }
    return counts.map((count, priority) => ({
      label: `P${priority}`,
      count,
      href: `/workspace/issues?priority=${priority}`,
      className:
        priority === 0
          ? "bg-red-400/75"
          : priority === 1
            ? "bg-amber-400/75"
            : priority === 2
              ? "bg-slate-400/65"
              : "bg-emerald-400/70",
    }));
  }, [tasks]);

  return (
    <main className="space-y-5" data-testid="workspace-dashboard">
      <section className="border-b border-admin-border pb-5">
        <p className="pc-page-eyebrow">Workspace</p>
        <div className="mt-2 flex flex-col gap-3 lg:flex-row lg:items-end lg:justify-between">
          <div>
            <h1 className="pc-page-title">{activeCompany?.display_name ?? "Company OS"}</h1>
            <p className="pc-page-desc max-w-2xl">
              A simple read on what is running, what needs you, and where to go next.
            </p>
          </div>
          <div
            className={cn(
              "inline-flex w-fit items-center gap-2 rounded-md border px-3 py-2 text-sm",
              healthOk
                ? "border-emerald-500/35 bg-emerald-50 text-emerald-700"
                : "border-amber-500/25 bg-amber-50 text-amber-700",
            )}
          >
            {healthOk ? <CheckCircle2 className="size-4" /> : <AlertTriangle className="size-4" />}
            <span>{healthOk ? "API healthy" : healthLabel ?? "Health check pending"}</span>
          </div>
        </div>

        {!companyId ? (
          <div className="mt-4 rounded-md border border-amber-500/25 bg-amber-50 px-3 py-2 text-sm text-amber-800">
            Select or create a company to load live workspace data.
          </div>
        ) : null}
        {companiesError ? (
          <div className="mt-4 rounded-md border border-red-500/25 bg-red-50 px-3 py-2 text-sm text-red-700">
            Could not load companies: {companiesError.message}
          </div>
        ) : null}
        {!healthOk && healthDetail ? (
          <div className="mt-4 rounded-md border border-admin-border bg-admin-card px-3 py-2 text-sm text-muted-foreground">
            <p>{healthDetail}</p>
            {healthRecoveryCommand ? (
              <code className="mt-2 block font-mono text-[11px] text-foreground">{healthRecoveryCommand}</code>
            ) : null}
          </div>
        ) : null}
      </section>

      <section className="grid gap-3 md:grid-cols-4">
        {[
          { label: "Agents", value: String(agents.length || opsOverview?.overview.agents_total || 0), icon: Bot },
          { label: "Open work", value: String(taskSummary.open.length || opsOverview?.overview.tasks_open || 0), icon: ClipboardList },
          {
            label: "Needs you",
            value: String(taskSummary.needsHuman.length || opsOverview?.overview.tasks_requires_human || 0),
            icon: ShieldCheck,
            urgent: (taskSummary.needsHuman.length || opsOverview?.overview.tasks_requires_human || 0) > 0,
          },
          { label: "Spend", value: money(opsOverview?.overview.spend_total_usd), icon: CircleDollarSign },
        ].map((stat) => (
          <div key={stat.label} className="border border-admin-border bg-admin-card px-4 py-3">
            <div className="flex items-center justify-between gap-3">
              <p className="font-mono text-[10px] uppercase tracking-wide text-muted-foreground">{stat.label}</p>
              <stat.icon className={cn("size-4", stat.urgent ? "text-amber-600 dark:text-amber-300" : "text-muted-foreground")} />
            </div>
            <p
              className={cn(
                "mt-2 text-2xl font-semibold tracking-tight",
                stat.urgent ? "text-amber-700 dark:text-amber-200" : "text-foreground",
              )}
            >
              {stat.value}
            </p>
          </div>
        ))}
      </section>

      <section className="border border-admin-border bg-admin-card p-4">
        <div className="mb-4 flex items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-2">
            <BarChart3 className="size-4 text-primary" />
            <div className="min-w-0">
              <h2 className="text-base font-semibold text-foreground">Work graph</h2>
              <p className="mt-1 text-sm text-muted-foreground">Click a bar to drill into that slice of work.</p>
            </div>
          </div>
          <Link href="/workspace/issues" className="inline-flex items-center gap-1 text-sm text-primary hover:underline">
            Tasks
            <ArrowRight className="size-3.5" />
          </Link>
        </div>
        <div className="grid gap-5 lg:grid-cols-2">
          <WorkGraphBars title="Status" segments={statusGraph} />
          <WorkGraphBars title="Priority" segments={priorityGraph} />
        </div>
      </section>

      <section className="grid gap-5 xl:grid-cols-[minmax(0,1.2fr)_360px]">
        <div className="border border-admin-border bg-admin-card p-4">
          <div className="mb-3 flex items-center justify-between gap-3">
            <div>
              <h2 className="text-base font-semibold text-foreground">Needs attention</h2>
              <p className="mt-1 text-sm text-muted-foreground">Approval, blocked, or currently running work.</p>
            </div>
            <Link href="/workspace/issues" className="text-sm text-primary hover:underline">
              View all
            </Link>
          </div>

          {attentionTasks.length === 0 ? (
            <div className="rounded-md border border-admin-border bg-background/40 px-3 py-8 text-center text-sm text-muted-foreground">
              No urgent work surfaced.
            </div>
          ) : (
            <div className="divide-y divide-admin-border">
              {attentionTasks.map((task) => (
                <div
                  key={task.id}
                  className="grid grid-cols-[90px_minmax(0,1fr)_auto] items-center gap-3 py-3"
                >
                  <span className="font-mono text-[11px] text-muted-foreground">{taskNumber(task)}</span>
                  <button type="button" onClick={() => openTask(task)} className="min-w-0 text-left">
                    <span className="block truncate text-sm font-medium text-foreground hover:text-primary">{task.title}</span>
                    <span className="mt-1 block truncate text-xs text-muted-foreground">
                      {task.owner_persona ?? task.checked_out_by ?? "unassigned"} · {task.requires_human ? "needs your decision" : task.state}
                    </span>
                  </button>
                  {task.run?.run_id && companySlug ? (
                    <Link
                      href={companyScopedRunHref(companySlug, task.run.run_id)}
                      className={cn("whitespace-nowrap rounded border px-2 py-1 font-mono text-[10px] uppercase transition-colors hover:border-primary/40 hover:text-primary", taskTone(task))}
                    >
                      {attentionActionLabel(task)}
                    </Link>
                  ) : (
                    <Link
                      href={taskAttentionHref(task)}
                      onClick={() => setPropertiesSelection({ kind: "task", id: task.id, title: task.title })}
                      className={cn("whitespace-nowrap rounded border px-2 py-1 font-mono text-[10px] uppercase transition-colors hover:border-primary/40 hover:text-primary", taskTone(task))}
                    >
                      {attentionActionLabel(task)}
                    </Link>
                  )}
                </div>
              ))}
            </div>
          )}
        </div>

        <aside className="space-y-3">
          <div className="border border-admin-border bg-admin-card p-4">
            <div className="flex items-center gap-2">
              <GitBranch className="size-4 text-primary" />
              <h2 className="text-base font-semibold text-foreground">Go to work</h2>
            </div>
            <div className="mt-3 grid gap-2">
              {[
                { href: "/workspace/beads", label: "Beads ledger", hint: "Task graph and ready work" },
                { href: "/workspace/approvals", label: "Approvals", hint: "Human decisions waiting" },
                { href: "/workspace/agents", label: "Agents", hint: "Roster, roles, reputation" },
                { href: "/workspace/runtime", label: "Runtime", hint: "API, daemons, sandbox lane" },
                { href: "/workspace/pixels", label: "Pixels floor", hint: "Visual ops camera" },
              ].map((item) => (
                <Link
                  key={item.href}
                  href={item.href}
                  className="rounded-md border border-admin-border bg-background/30 px-3 py-2 hover:bg-background/60"
                >
                  <span className="block text-sm font-medium text-foreground">{item.label}</span>
                  <span className="mt-0.5 block text-xs text-muted-foreground">{item.hint}</span>
                </Link>
              ))}
            </div>
          </div>
        </aside>
      </section>
    </main>
  );
}
