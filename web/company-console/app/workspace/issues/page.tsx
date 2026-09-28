"use client";

import { Suspense, useCallback, useEffect, useMemo, useState } from "react";
import { useRouter, useSearchParams } from "next/navigation";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  Ban,
  CheckCircle2,
  Circle,
  LayoutList,
  Kanban,
  Plus,
  Trash2,
  UserCheck,
} from "lucide-react";
import { KanbanBoardPanel } from "@/app/components/console/KanbanBoardPanel";
import { Skeleton } from "@/app/components/ui/skeleton";
import { WorkspaceNewIssueForm } from "@/app/components/console/WorkspaceNewIssueForm";
import { FlywheelClaimHandoff } from "@/app/components/workspace/FlywheelClaimHandoff";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { capabilityRefsFromTask, workspaceAttachmentPathsFromTask } from "@/app/components/TaskListPanel";
import { taskToPcIssue } from "@/app/lib/hsm-api-adapter";
import type { HsmCompanyAgentRow, HsmTaskRow } from "@/app/lib/hsm-api-types";
import { useCompanyAgents, useCompanyTasks } from "@/app/lib/hsm-queries";
import {
  buildIssueSpecFromPlan,
  buildIssueTitleFromPlan,
  isDoneTask,
  isPlanTask,
  truncatePath,
} from "@/app/lib/workspace-issue";
import { cn } from "@/app/lib/utils";
import { companyScopedAgentHref } from "@/app/lib/company-scoped-routes";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";
import { suggestWorkGroups } from "@/app/lib/task-work-groups";

/* ─── Filter matching ─────────────────────────────────────────────────────── */

function taskMatchesQuery(task: HsmTaskRow, sp: URLSearchParams): boolean {
  const ids = sp.get("ids");
  if (ids) {
    const want = new Set(ids.split(",").filter(Boolean));
    if (want.size > 0 && !want.has(task.id)) return false;
  }
  const priority = sp.get("priority");
  if (priority !== null && priority !== "") {
    const p = Number(priority);
    if (Number.isFinite(p) && (task.priority ?? 0) !== p) return false;
  }
  const state = sp.get("state");
  if (state && task.state !== state) return false;
  const f = sp.get("filter");
  if (f === "in_progress" && !(/progress|doing|active/i.test(task.state) || !!task.checked_out_by)) return false;
  if (f === "open" && !/open|todo|pending/i.test(task.state)) return false;
  if (f === "blocked" && !/block/i.test(task.state)) return false;
  if (f === "completed" && !/done|complete|closed/i.test(task.state)) return false;
  const view = sp.get("view");
  if ((view === "waiting_admin" || view === "pending_approvals") && task.decision_mode !== "admin_required") return false;
  if (view === "human_inbox") {
    const needs = task.requires_human === true || task.state === "waiting_admin" || task.state === "blocked";
    if (!needs) return false;
  }
  const project = sp.get("project");
  if (project && project !== "" && task.project_id !== project) return false;
  return true;
}

/* ─── Status helpers ─────────────────────────────────────────────────────── */

function isRunFailed(task: HsmTaskRow): boolean {
  return (task.run?.status ?? "").toLowerCase() === "error";
}

function isRunRunning(task: HsmTaskRow): boolean {
  return (task.run?.status ?? "").toLowerCase() === "running";
}

function isTaskActive(task: HsmTaskRow): boolean {
  if (isRunFailed(task)) return false;
  if (isRunRunning(task)) return true;
  return /progress|doing|active/i.test(task.state);
}

function isDoneState(state: string): boolean {
  return /done|complete|closed/i.test(state);
}

function getTaskFailureHint(task: HsmTaskRow): string | null {
  const tail = (task.run?.log_tail ?? "").trim();
  if (!tail) return null;
  const recovery = getTaskRecoveryHint(task);
  if (recovery) return null;
  if (/llm unavailable for agentic execution/i.test(tail)) return "LLM provider unreachable";
  if (/no llm providers configured/i.test(tail)) return "No LLM provider configured";
  if (/no tool calls were executed/i.test(tail)) return "No tool calls executed";
  if (/no successful non-dispatch tool completions observed/i.test(tail)) return "All tool calls failed";
  if (/agentic tool loop ended without a final answer/i.test(tail)) return "Hit max turns without answer";
  if (/no space left on device|os error 28/i.test(tail)) return "Disk full";

  // A provider rejecting the configured model is an operator-fixable config
  // problem, not an agent failure — name the model so it can be corrected.
  const missingModel = tail.match(/model '([^']+)' not found/i);
  if (missingModel) return `Model not available: ${missingModel[1]}`;
  if (/all providers failed/i.test(tail)) return "All providers failed";

  // The worker's step log is the single most common tail, and it is what used
  // to reach the raw fallback below: dozens of repetitions of
  // "rlm step N: status=error exit=Some(1)". Count them instead of pasting them.
  const stepErrors = (tail.match(/\bstatus=error\b/g) ?? []).length;
  if (stepErrors > 0) {
    const stepOk = (tail.match(/\bstatus=success\b/g) ?? []).length;
    const steps = stepErrors === 1 ? "1 step" : `${stepErrors} steps`;
    return stepOk > 0 ? `${steps} failed, ${stepOk} succeeded` : `${steps} failed`;
  }

  // Deliberately NOT `tail.slice(0, 120)`. That pasted worker stdout into the
  // task ledger — half a JSON-RPC envelope or a truncated stack — which reads as
  // corruption and tells an operator nothing they can act on. The full tail is
  // still one hover away (the title attribute) and one click away (the row opens
  // the run's receipt), so nothing is lost by refusing to guess a summary here.
  return "Run failed — open for the receipt";
}

function firstJsonObjectSlice(text: string): string | null {
  const start = text.indexOf("{");
  if (start < 0) return null;
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = start; i < text.length; i += 1) {
    const ch = text[i];
    if (inString) {
      if (escaped) escaped = false;
      else if (ch === "\\") escaped = true;
      else if (ch === "\"") inString = false;
      continue;
    }
    if (ch === "\"") inString = true;
    else if (ch === "{") depth += 1;
    else if (ch === "}") {
      depth -= 1;
      if (depth === 0) return text.slice(start, i + 1);
    }
  }
  return null;
}

function getTaskRecoveryHint(task: HsmTaskRow): string | null {
  const tail = (task.run?.log_tail ?? "").trim();
  if (!tail) return null;
  const status = (task.run?.status ?? task.state ?? "").toLowerCase();
  if (/terminal DONE marker/i.test(tail) && /llm error|all providers failed|http 404/i.test(tail)) {
    if (/success|done|complete|closed/.test(status) || isDoneState(task.state)) {
      return "Recovered after terminal DONE";
    }
  }
  const jsonSlice = firstJsonObjectSlice(tail);
  if (!jsonSlice) return null;
  let parsed: JsonValue;
  try {
    parsed = JSON.parse(jsonSlice);
  } catch {
    return null;
  }
  if (!isRecordValue(parsed)) return null;
  const obj = parsed;
  if (obj.kind !== "repo_diagnosis" || obj.terminal_outcome !== "success") return null;
  const evidence = Array.isArray(obj.evidence) ? obj.evidence : [];
  const counts = new Map<string, number>();
  for (const item of evidence) {
    if (!isRecordValue(item)) continue;
    const tool = item.tool;
    if (isStringValue(tool) && tool.trim()) counts.set(tool.trim(), (counts.get(tool.trim()) ?? 0) + 1);
  }
  const tools = [...counts.entries()]
    .map(([tool, count]) => (count > 1 ? `${tool} x${count}` : tool))
    .join(", ");
  return tools ? `Recovered: ${tools}` : "Recovered from worker evidence";
}

type StatusKind = "done" | "active" | "blocked" | "needs-you" | "default";

function getStatusKind(task: HsmTaskRow): StatusKind {
  if (isRunFailed(task) && !isDoneState(task.state)) return "blocked";
  if (task.requires_human && !isDoneState(task.state)) return "needs-you";
  if (isDoneState(task.state)) return "done";
  if (isTaskActive(task)) return "active";
  if (/block/i.test(task.state)) return "blocked";
  if (/wait.*admin|needs.*human/i.test(task.state)) return "needs-you";
  return "default";
}

function StatusDot({ kind }: { kind: StatusKind }) {
  if (kind === "done")
    return <CheckCircle2 className="size-4 text-emerald-500" strokeWidth={2} />;
  if (kind === "active")
    return (
      <span className="relative flex size-4 items-center justify-center">
        <span className="absolute inline-flex size-2.5 animate-ping rounded-full bg-blue-400 opacity-50" />
        <span className="relative inline-flex size-2.5 rounded-full bg-blue-400" />
      </span>
    );
  if (kind === "blocked")
    return <Ban className="size-4 text-red-400" strokeWidth={1.5} />;
  if (kind === "needs-you")
    return <AlertCircle className="size-4 text-amber-400" strokeWidth={1.5} />;
  return <Circle className="size-4 text-[color:var(--apple-tertiary-label)]" strokeWidth={1.5} />;
}

/* ─── Reassign menu ──────────────────────────────────────────────────────── */

function ReassignMenu({ taskId, agents, apiBase, companySlug, onDone }: {
  taskId: string;
  agents: HsmCompanyAgentRow[];
  apiBase: string;
  companySlug?: string;
  onDone: () => void;
}) {
  const router = useRouter();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);

  const assign = async (agent: HsmCompanyAgentRow) => {
    setBusy(true);
    try {
      const res = await fetch(`${apiBase}/api/company/tasks/${taskId}/checkout`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ agent_ref: agent.name }),
      });
      if (res.ok) {
        setOpen(false);
        onDone();
        if (companySlug) router.push(companyScopedAgentHref(companySlug, agent.id, "tab=workspace"));
      }
    } finally { setBusy(false); }
  };

  return (
    <div className="relative">
      <button
        type="button"
        disabled={busy}
        onClick={() => setOpen((v) => !v)}
        className="flex items-center gap-1 rounded-lg px-2.5 py-1.5 text-[12px] font-medium text-[color:var(--apple-secondary-label)] transition-colors hover:bg-[color:var(--apple-surface-2)] hover:text-[color:var(--apple-label)] disabled:opacity-40"
      >
        <UserCheck className="size-3.5" />
        Reassign
      </button>
      {open && (
        <>
          <div className="fixed inset-0 z-10" onClick={() => setOpen(false)} />
          <div className="absolute left-0 top-full z-20 mt-1 min-w-[160px] overflow-hidden rounded-lg border border-[color:var(--apple-separator)] bg-white py-1 shadow-lg">
            {agents.map((a) => (
              <button
                key={a.id}
                type="button"
                disabled={busy}
                onClick={() => void assign(a)}
                className="block w-full px-3 py-2 text-left text-[13px] text-[color:var(--apple-label)] transition-colors hover:bg-[color:var(--apple-surface-2)]"
              >
                {a.title ?? a.name}
              </button>
            ))}
            {agents.length === 0 && <p className="px-3 py-2 text-[12px] text-[color:var(--apple-secondary-label)]">No agents</p>}
          </div>
        </>
      )}
    </div>
  );
}

/* ─── Delete confirm ─────────────────────────────────────────────────────── */

function DeleteButton({ taskId, companyId, apiBase, onDone }: {
  taskId: string;
  companyId: string;
  apiBase: string;
  onDone: () => void;
}) {
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);

  const del = async () => {
    setBusy(true);
    try {
      const res = await fetch(`${apiBase}/api/company/companies/${companyId}/tasks/${taskId}`, { method: "DELETE" });
      if (res.ok) onDone();
    } finally { setBusy(false); setConfirm(false); }
  };

  if (confirm) return (
    <span className="flex items-center gap-1">
      <button type="button" disabled={busy} onClick={() => void del()}
        className="rounded-lg px-2.5 py-1.5 text-[12px] font-medium text-red-400 transition-colors hover:bg-red-500/10 disabled:opacity-40">
        {busy ? "…" : "Delete?"}
      </button>
      <button type="button" onClick={() => setConfirm(false)}
        className="rounded-lg px-2 py-1.5 text-[12px] text-[color:var(--apple-secondary-label)] transition-colors hover:text-[color:var(--apple-label)]">
        Cancel
      </button>
    </span>
  );

  return (
    <button type="button" onClick={() => setConfirm(true)}
      className="flex items-center gap-1 rounded-lg px-2.5 py-1.5 text-[12px] font-medium text-[color:var(--apple-secondary-label)] transition-colors hover:bg-red-50 hover:text-red-600">
      <Trash2 className="size-3.5" />
      Delete
    </button>
  );
}

/* ─── Task row ───────────────────────────────────────────────────────────── */

function TaskRow({
  issue, task, agents, apiBase, companyId, companySlug, onRefresh, onSelect, onBuildPlan, buildPending,
}: {
  issue: ReturnType<typeof taskToPcIssue>;
  task: HsmTaskRow;
  agents: HsmCompanyAgentRow[];
  apiBase: string;
  companyId: string;
  companySlug?: string;
  onRefresh: () => void;
  onSelect: () => void;
  onBuildPlan: () => void;
  buildPending: boolean;
}) {
  const [markingDone, setMarkingDone] = useState(false);
  const statusKind = getStatusKind(task);
  const isDone = statusKind === "done";
  const recoveryHint = getTaskRecoveryHint(task);
  const failureHint = getTaskFailureHint(task);
  const caps = capabilityRefsFromTask(task);
  const wsPaths = workspaceAttachmentPathsFromTask(task);
  const assignee = task.checked_out_by ?? task.owner_persona ?? null;
  const isPlan = isPlanTask(task);
  const isRunning = isRunRunning(task);

  const markDone = async () => {
    setMarkingDone(true);
    try {
      const res = await fetch(`${apiBase}/api/company/tasks/${task.id}/state`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ state: "done" }),
      });
      if (res.ok) onRefresh();
    } finally { setMarkingDone(false); }
  };

  return (
    <div
      className={cn(
        "group relative border-b border-[color:var(--apple-separator)] last:border-b-0",
        "transition-colors duration-[130ms] hover:bg-[color:var(--apple-surface-2)]",
        isDone && "opacity-60 hover:opacity-90",
      )}
    >
      <div className="flex items-start gap-3 px-4 py-3">
        {/* Status indicator */}
        <button
          type="button"
          onClick={() => !isDone && void markDone()}
          disabled={isDone || markingDone}
          className="mt-0.5 shrink-0 rounded-full outline-none focus-visible:ring-2 focus-visible:ring-primary/25 disabled:cursor-default"
          title={isDone ? "Done" : "Mark as done"}
        >
          <StatusDot kind={statusKind} />
        </button>

        {/* Main content */}
        <div className="min-w-0 flex-1" data-task-row={issue.id}>
          <button type="button" className="w-full text-left" onClick={onSelect}>
            <span className={cn(
              "block text-[14px] font-medium leading-snug",
              isDone ? "text-[color:var(--apple-tertiary-label)] line-through" : "text-[color:var(--apple-label)]",
            )}>
              {issue.title}
            </span>
          </button>

          {/* Secondary row */}
          <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-0.5">
            <span className="text-[11px] text-[color:var(--apple-tertiary-label)]">{issue.identifier}</span>

            {wsPaths.length > 0 ? (
              <span className="inline-flex items-center gap-1 text-[11px] text-[color:var(--apple-secondary-label)]">
                <span className="text-[color:var(--apple-tertiary-label)]">Workspace</span>
                {wsPaths.length === 1
                  ? truncatePath(wsPaths[0]!).split("/").pop()
                  : `${wsPaths.length} files`}
              </span>
            ) : null}

            {assignee ? (
              <span className="text-[11px] text-[color:var(--apple-secondary-label)]">{assignee}</span>
            ) : null}

            {isRunning ? (
              <span className="inline-flex items-center gap-1 text-[11px] font-medium text-blue-400">
                <span className="size-1.5 rounded-full bg-blue-400 animate-pulse" />
                running
              </span>
            ) : null}

            {isPlan ? (
              isDoneTask(task) ? (
                <button
                  type="button"
                  disabled={buildPending}
                  onClick={onBuildPlan}
                  className="text-[11px] font-medium text-violet-400 transition-colors hover:text-violet-300 disabled:opacity-50"
                >
                  Build from plan →
                </button>
              ) : (
                <span className="text-[11px] font-medium text-violet-400">plan draft</span>
              )
            ) : null}

            {task.requires_human && !isDone ? (
              <span className="text-[11px] font-medium text-amber-400">needs your input</span>
            ) : null}

            {recoveryHint && !isDone ? (
              <button
                type="button"
                onClick={onSelect}
                title={task.run?.log_tail ?? undefined}
                className="text-[11px] text-emerald-500/80 underline-offset-2 hover:underline"
              >
                ↳ {recoveryHint}
              </button>
            ) : null}

            {/* Clickable: the summary is deliberately lossy, so the way back to
                the underlying evidence has to be one interaction, not a hunt.
                Hover gives the raw tail; the click opens the run's receipt. */}
            {failureHint && !isDone ? (
              <button
                type="button"
                onClick={onSelect}
                title={task.run?.log_tail ?? undefined}
                className="text-[11px] text-red-400 underline-offset-2 hover:underline"
              >
                ↳ {failureHint}
              </button>
            ) : null}

            {caps
              .filter((c) => c.kind !== "mode")
              .filter((c, i, arr) => arr.findIndex((x) => x.kind === c.kind && x.ref === c.ref) === i)
              .slice(0, 2)
              .map((c, ci) => (
                <span key={`${issue.id}-${c.kind}-${c.ref}-${ci}`}
                  className="text-[11px] text-emerald-500/70">
                  {c.ref.length > 24 ? `${c.ref.slice(0, 22)}…` : c.ref}
                </span>
              ))}
          </div>
        </div>

        {/* Hover actions */}
        <div className={cn(
          "flex shrink-0 items-center gap-0.5 transition-opacity duration-[130ms]",
          "opacity-0 group-focus-within:opacity-100 group-hover:opacity-100",
        )}>
          {!isDone ? (
            <button
              type="button"
              disabled={markingDone}
              onClick={() => void markDone()}
              className="flex items-center gap-1 rounded-lg px-2.5 py-1.5 text-[12px] font-medium text-[color:var(--apple-secondary-label)] transition-colors hover:bg-emerald-50 hover:text-emerald-700 disabled:opacity-40"
            >
              <CheckCircle2 className="size-3.5" />
              Done
            </button>
          ) : null}
          <ReassignMenu taskId={task.id} agents={agents} apiBase={apiBase} companySlug={companySlug} onDone={onRefresh} />
          <DeleteButton taskId={task.id} companyId={companyId} apiBase={apiBase} onDone={onRefresh} />
        </div>
      </div>
    </div>
  );
}

/* ─── Filter pill ────────────────────────────────────────────────────────── */

type FilterId = "all" | "active" | "needs-you" | "blocked" | "done";

type CreateTaskBody = { title: string; specification: string | null; parent_task_id?: string };

const FILTERS: { id: FilterId; label: string }[] = [
  { id: "all", label: "All" },
  { id: "active", label: "Active" },
  { id: "needs-you", label: "Needs you" },
  { id: "blocked", label: "Blocked" },
  { id: "done", label: "Done" },
];

function matchesLocalFilter(task: HsmTaskRow, filter: FilterId): boolean {
  if (filter === "all") return true;
  if (filter === "active") return isTaskActive(task);
  if (filter === "blocked") return /block/i.test(task.state) || isRunFailed(task);
  if (filter === "done") return isDoneState(task.state);
  if (filter === "needs-you") return !!(task.requires_human && !isDoneState(task.state));
  return true;
}

/* ─── Page ───────────────────────────────────────────────────────────────── */

function IssuesContent() {
  const searchParams = useSearchParams();
  const qc = useQueryClient();
  const { apiBase, companyId, setCompanyId, companies, setPropertiesSelection, propertiesSelection } = useWorkspace();
  const company = companies.find((c) => c.id === companyId);
  const prefix = (company?.issue_key_prefix ?? "HSM").toUpperCase();

  const { data: tasks = [], isLoading, error } = useCompanyTasks(apiBase, companyId);
  const { data: agentsRaw = [] } = useCompanyAgents(apiBase, companyId);

  const [viewMode, setViewMode] = useState<"list" | "board">("list");
  const [localFilter, setLocalFilter] = useState<FilterId>("all");
  const [showCreateForm, setShowCreateForm] = useState(false);

  const requestedCompanyId = searchParams.get("company");
  const handoffIntent = searchParams.get("intent");
  const handoffBeadId = searchParams.get("bead");
  const handoffId = searchParams.get("handoff");
  const handoffTaskId = searchParams.get("focus");

  useEffect(() => {
    if (!requestedCompanyId || requestedCompanyId === companyId) return;
    if (companies.some((candidate) => candidate.id === requestedCompanyId)) setCompanyId(requestedCompanyId);
  }, [requestedCompanyId, companyId, companies, setCompanyId]);

  const activeAgents = useMemo(
    () =>
      agentsRaw
        .filter((a) => (a.status ?? "").toLowerCase() !== "terminated" && a.name.trim())
        .sort((a, b) => a.name.localeCompare(b.name)),
    [agentsRaw],
  );

  const firstAgent = agentsRaw
    .filter((a) => (a.status ?? "").toLowerCase() !== "terminated")
    .sort((a, b) => a.name.localeCompare(b.name))[0];
  const assigneePersona = firstAgent?.name ?? "";
  const assigneeDisplayName = firstAgent?.title ?? firstAgent?.name ?? company?.display_name ?? "Agent";

  const createTask = useMutation({
    mutationFn: async (overrides: { title: string; specification?: string | null; parentTaskId?: string }) => {
      const title = overrides.title.trim();
      if (!title) throw new Error("Title is required.");
      const body: CreateTaskBody = {
        title,
        specification: overrides.specification ?? null,
      };
      if (overrides.parentTaskId) body.parent_task_id = overrides.parentTaskId;
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/tasks`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      const response = await r.json().catch(() => null);
      const j = isRecordValue(response) ? response : null;
      if (!r.ok) throw new Error(isStringValue(j?.error) ? j.error : `${r.status}`);
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "intelligence", apiBase, companyId] });
      setShowCreateForm(false);
    },
  });

  const refresh = useCallback(() => {
    void qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
  }, [qc, apiBase, companyId]);

  // Apply URL-based filters first, then local filter tab
  const urlFiltered = useMemo(() => {
    const sp = new URLSearchParams(searchParams.toString());
    const hasUrlFilters = sp.has("ids") || sp.has("priority") || sp.has("state") || sp.has("filter") || sp.has("view") || sp.has("project");
    return hasUrlFilters ? tasks.filter((t) => taskMatchesQuery(t, sp)) : tasks;
  }, [tasks, searchParams]);

  const filtered = useMemo(
    () => urlFiltered.filter((t) => matchesLocalFilter(t, localFilter)),
    [urlFiltered, localFilter],
  );

  const issues = useMemo(() => filtered.map((t) => taskToPcIssue(t, prefix)), [filtered, prefix]);
  const suggestedGroups = useMemo(() => suggestWorkGroups(filtered), [filtered]);

  // Stats on all tasks (not filtered)
  const totalActive = useMemo(() => tasks.filter(isTaskActive).length, [tasks]);
  const totalNeedsYou = useMemo(() => tasks.filter((t) => t.requires_human && !isDoneState(t.state)).length, [tasks]);
  const totalDone = useMemo(() => tasks.filter((t) => isDoneState(t.state)).length, [tasks]);
  const totalFailed = useMemo(() => tasks.filter((t) => isRunFailed(t) && !isDoneState(t.state)).length, [tasks]);

  // Count per filter tab
  const tabCounts: Record<FilterId, number> = useMemo(() => ({
    all: urlFiltered.length,
    active: urlFiltered.filter(isTaskActive).length,
    "needs-you": urlFiltered.filter((t) => !!(t.requires_human && !isDoneState(t.state))).length,
    blocked: urlFiltered.filter((t) => /block/i.test(t.state) || isRunFailed(t)).length,
    done: urlFiltered.filter((t) => isDoneState(t.state)).length,
  }), [urlFiltered]);

  // Deep-link focus — ?focus=TASK_ID always wins, even over an open agent panel
  useEffect(() => {
    const id = searchParams.get("focus");
    if (!id || tasks.length === 0) return;
    if (propertiesSelection?.kind === "task" && propertiesSelection.id === id) return;
    const t = tasks.find((x) => x.id === id);
    if (!t) return;
    const pc = taskToPcIssue(t, prefix);
    setPropertiesSelection({ kind: "task", id: t.id, title: `${pc.identifier} · ${t.title}` });
    requestAnimationFrame(() => {
      document.querySelector(`[data-task-row="${id}"]`)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    });
  }, [searchParams, tasks, prefix, setPropertiesSelection, propertiesSelection]);

  if (!companyId) return <p className="text-[14px] text-[color:var(--apple-secondary-label)]">Select a company in the header.</p>;

  // Board view — full-height, no extra padding
  if (viewMode === "board") {
    return (
      <div className="flex flex-col h-full -mx-5 -my-5" style={{ height: "calc(100vh - 56px)" }}>
        {/* Board toolbar */}
        <div className="flex flex-shrink-0 items-center justify-between border-b border-[color:var(--apple-separator)] px-5 py-2">
          <h1 className="text-[15px] font-semibold tracking-tight text-[color:var(--apple-label)]">Board</h1>
          <button
            type="button"
            onClick={() => setViewMode("list")}
            className="flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-[12px] font-medium text-[color:var(--apple-secondary-label)] transition-colors hover:bg-[color:var(--apple-surface-2)] hover:text-[color:var(--apple-label)]"
          >
            <LayoutList className="size-3.5" />
            List view
          </button>
        </div>
        <div className="flex-1 overflow-hidden">
          <KanbanBoardPanel />
        </div>
      </div>
    );
  }

  if (error) return (
    <div className="rounded-xl border border-red-500/20 bg-red-500/5 p-4 text-[14px] text-red-400">
      {error instanceof Error ? error.message : String(error)}
    </div>
  );

  return (
    <div className="space-y-4" data-testid="tasks-command-list">
      {handoffIntent === "prepare-claim" && requestedCompanyId && handoffTaskId && handoffBeadId && handoffId && companyId ? (
        <FlywheelClaimHandoff
          apiBase={apiBase}
          companyId={companyId}
          requestedCompanyId={requestedCompanyId}
          taskId={handoffTaskId}
          beadId={handoffBeadId}
          handoffId={handoffId}
        />
      ) : null}
      {/* Page header */}
      <div className="flex items-start justify-between gap-4">
        <div>
        <h1 className="text-[24px] font-semibold tracking-[-0.03em] text-[color:var(--apple-label)]">Tasks</h1>
        <p className="mt-1 text-[12px] text-[color:var(--apple-secondary-label)]">
          {isLoading ? "Loading…" : (
            <>
              {tasks.length} total
              {totalActive > 0 && <> · <span className="text-blue-600">{totalActive} active</span></>}
              {totalNeedsYou > 0 && <> · <span className="text-amber-700">{totalNeedsYou} need you</span></>}
              {totalFailed > 0 && <> · <span className="text-red-600">{totalFailed} failed</span></>}
              {totalDone > 0 && <> · {totalDone} done</>}
            </>
          )}
        </p>
        </div>
        <button
          type="button"
          onClick={() => setViewMode("board")}
          className="mt-1 flex items-center gap-1.5 rounded-lg border border-[color:var(--apple-separator)] bg-white px-2.5 py-1.5 text-[12px] font-medium text-[color:var(--apple-secondary-label)] transition-colors hover:border-primary/30 hover:text-primary"
        >
          <Kanban className="size-3.5" />
          Board
        </button>
      </div>

      {suggestedGroups.length > 0 ? (
        <section aria-labelledby="suggested-work-groups-title" className="rounded-lg border border-[color:var(--apple-separator)] bg-white p-4" data-testid="suggested-work-groups">
          <h2 id="suggested-work-groups-title" className="text-[13px] font-semibold text-[color:var(--apple-label)]">Related work</h2>
          <p className="mt-1 text-[12px] text-[color:var(--apple-secondary-label)]">Suggestions from shared projects or exact workspace attachments. Review the tasks before planning work; these links do not establish dependencies.</p>
          <div className="mt-3 grid gap-2 md:grid-cols-2">
            {suggestedGroups.map((group) => <details key={group.key} className="rounded-md border border-[color:var(--apple-separator)] px-3 py-2">
              <summary className="cursor-pointer text-[12px] font-medium text-[color:var(--apple-label)]">{group.tasks.length} tasks · {group.basis}</summary>
              <ul className="mt-2 space-y-1 border-t border-[color:var(--apple-separator)] pt-2">
                {group.tasks.map((task) => <li key={task.id}>
                  <button type="button" className="text-left text-[12px] text-primary hover:underline" onClick={() => setPropertiesSelection({ kind: "task", id: task.id, title: task.title })}>{task.title}</button>
                </li>)}
              </ul>
            </details>)}
          </div>
        </section>
      ) : null}

      {/* Filter tabs */}
      <div className="flex items-center gap-1 overflow-x-auto border-b border-[color:var(--apple-separator)] scrollbar-none" role="tablist" aria-label="Task status">
        {FILTERS.map(({ id, label }) => (
          <button
            key={id}
            type="button"
            onClick={() => setLocalFilter(id)}
            className={cn(
              "relative flex shrink-0 items-center gap-1.5 whitespace-nowrap px-3 py-2 text-[12.5px] font-medium transition-colors duration-[130ms]",
              localFilter === id
                ? "text-primary after:absolute after:inset-x-2 after:bottom-0 after:h-0.5 after:bg-primary"
                : "text-[color:var(--apple-secondary-label)] hover:text-[color:var(--apple-label)]",
            )}
          >
            {label}
            {tabCounts[id] > 0 && (
              <span className={cn(
                "rounded-full px-1.5 py-0.5 text-[10px] font-semibold leading-none",
                localFilter === id ? "bg-primary/10 text-primary" : "bg-[color:var(--apple-fill-secondary)] text-[color:var(--apple-tertiary-label)]",
              )}>
                {tabCounts[id]}
              </span>
            )}
          </button>
        ))}
      </div>

      {/* Task list */}
      <div className="overflow-hidden rounded-lg border border-[color:var(--apple-separator)] bg-white" data-testid="tasks-list-surface">

        {/* Inline create */}
        {showCreateForm ? (
          <div className="border-b border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)] px-4 py-4">
            <div className="mb-3 flex items-center justify-between">
              <span className="text-[13px] font-semibold text-[color:var(--apple-label)]">New task</span>
              <button
                type="button"
                onClick={() => setShowCreateForm(false)}
                className="text-[12px] text-[color:var(--apple-secondary-label)] transition-colors hover:text-[color:var(--apple-label)]"
              >
                Cancel
              </button>
            </div>
            <WorkspaceNewIssueForm
              apiBase={apiBase}
              companyId={companyId}
              assigneeDisplayName={assigneeDisplayName}
              assigneePersona={assigneePersona}
              idPrefix="issues-issue"
              showAttachBanner={false}
            />
          </div>
        ) : (
          <button
            type="button"
            onClick={() => setShowCreateForm(true)}
            className="flex w-full items-center gap-2.5 border-b border-[color:var(--apple-separator)] px-4 py-2.5 text-[12.5px] font-medium text-[color:var(--apple-secondary-label)] transition-colors duration-[130ms] hover:bg-primary/[0.025] hover:text-primary"
          >
            <Plus className="size-4" strokeWidth={1.5} />
            New task
          </button>
        )}

        {/* Rows */}
        {isLoading ? (
          Array.from({ length: 8 }).map((_, i) => (
            <div key={i} className="flex items-center gap-3 border-b border-[color:var(--apple-separator)] px-4 py-3 last:border-b-0">
              <Skeleton className="size-4 shrink-0 rounded-full bg-white/[0.05]" />
              <Skeleton className="h-4 flex-1 rounded bg-white/[0.05]" />
              <Skeleton className="h-3 w-20 rounded bg-white/[0.04]" />
            </div>
          ))
        ) : issues.length === 0 ? (
          <div className="py-16 text-center text-[14px] text-[color:var(--apple-secondary-label)]">
            {localFilter === "all" ? "No tasks yet." : `No ${localFilter} tasks.`}
          </div>
        ) : (
          issues.map((issue, idx) => {
            const task = filtered[idx]!;
            return (
              <TaskRow
                key={issue.id}
                issue={issue}
                task={task}
                agents={activeAgents}
                apiBase={apiBase}
                companyId={companyId!}
                companySlug={company?.slug}
                onRefresh={refresh}
                onSelect={() =>
                  setPropertiesSelection({ kind: "task", id: issue.id, title: `${issue.identifier} · ${issue.title}` })
                }
                onBuildPlan={() =>
                  createTask.mutate({
                    title: buildIssueTitleFromPlan(task.title),
                    specification: buildIssueSpecFromPlan(task.specification),
                    parentTaskId: task.id,
                  })
                }
                buildPending={createTask.isPending}
              />
            );
          })
        )}
      </div>
    </div>
  );
}

function IssuesFallback() {
  return (
    <div className="space-y-5">
      <div className="space-y-2">
        <Skeleton className="h-7 w-24 rounded-lg bg-white/[0.05]" />
        <Skeleton className="h-4 w-56 rounded bg-white/[0.04]" />
      </div>
      <div className="overflow-hidden rounded-lg border border-[color:var(--apple-separator)] bg-white">
        {Array.from({ length: 6 }).map((_, i) => (
          <div key={i} className="flex items-center gap-3 border-b border-[color:var(--apple-separator)] px-4 py-3 last:border-b-0">
            <Skeleton className="size-4 rounded-full bg-white/[0.05]" />
            <Skeleton className="h-4 flex-1 rounded bg-white/[0.05]" />
          </div>
        ))}
      </div>
    </div>
  );
}

export default function WorkspaceIssuesPage() {
  return (
    <Suspense fallback={<IssuesFallback />}>
      <IssuesContent />
    </Suspense>
  );
}
