"use client";

/**
 * KanbanBoardPanel — Statica-style board adapted to the Company OS Rust backend.
 *
 * Reads tasks from GET /api/company/companies/:id/board (board.rs)
 * Writes state via PATCH /api/company/tasks/:id/state (existing endpoint)
 *
 * Columns map directly to Company OS task states:
 *   open → Backlog
 *   in_progress → In Progress
 *   waiting_admin → Awaiting Review
 *   blocked → Blocked
 *   done → Done
 */

import { useCallback, useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  Bot,
  CheckCircle2,
  Circle,
  Clock,
  Loader2,
  RefreshCw,
  Timer,
  User,
} from "lucide-react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { getConsoleApiBase } from "@/app/lib/console-api-base";
import type { HsmTaskRow } from "@/app/lib/hsm-api-types";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import { cn } from "@/app/lib/utils";
import { TaskDecisionRecommendations } from "./TaskDecisionRecommendations";

// ── Column config (mirrors board.rs COLUMNS) ──────────────────────────────────

const COLUMNS = [
  { id: "backlog", label: "Backlog", state: "open", color: "#6b7280" },
  { id: "in_progress", label: "In Progress", state: "in_progress", color: "#3b82f6" },
  { id: "awaiting_review", label: "Awaiting Review", state: "waiting_admin", color: "#f59e0b" },
  { id: "blocked", label: "Blocked", state: "blocked", color: "#ef4444" },
  { id: "done", label: "Done", state: "done", color: "#10b981" },
] as const;

// Attention view (mirrors board.rs ATTENTION_COLUMNS). Each task's `attention`
// is derived server-side at read time from durable facts — it is never stored,
// so these columns are triage groupings, not states a card can be dragged into.
const ATTENTION_COLUMNS = [
  { id: "needs_you", label: "Needs you", color: "#f59e0b" },
  { id: "working", label: "Working", color: "#3b82f6" },
  { id: "in_review", label: "In review", color: "#a855f7" },
  { id: "ready", label: "Ready", color: "#10b981" },
  { id: "queued", label: "Queued", color: "#6b7280" },
  { id: "done", label: "Done", color: "#374151" },
] as const;

type BoardView = "state" | "attention";

// ── Board data types ──────────────────────────────────────────────────────────

type BoardTask = HsmTaskRow & {
  run_status?: string | null;
  attention?: string | null;
  attention_reason?: string | null;
};

type BoardAgent = {
  id: string;
  name: string;
  title?: string | null;
  role: string;
  status: string;
  adapter_type?: string | null;
};

type BoardData = {
  company_id: string;
  total_tasks: number;
  columns: Array<{
    id: string;
    label: string;
    state: string;
    color: string;
    terminal: boolean;
    task_count: number;
    tasks: BoardTask[];
  }>;
  agents: BoardAgent[];
};

// ── Fetch hooks ───────────────────────────────────────────────────────────────

function useBoardData(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "board", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/board`);
      if (!r.ok) throw new Error(`board ${r.status}`);
      // SAFETY: this endpoint owns the BoardData envelope consumed by the column renderer.
      return r.json() as Promise<BoardData>;
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

function useMoveTask(apiBase: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ taskId, toState }: { taskId: string; toState: string }) => {
      const r = await fetch(`${apiBase}/api/company/tasks/${taskId}/state`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ state: toState, actor: "operator" }),
      });
      if (!r.ok) {
        const raw = await r.json().catch(() => ({}));
        const body = isRecordValue(raw) ? raw : {};
        throw new Error(
          (isStringValue(body.error) ? body.error : undefined) ?? `state ${r.status}`,
        );
      }
      return r.json();
    },
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["hsm", "board"] });
      qc.invalidateQueries({ queryKey: ["hsm", "tasks"] });
    },
  });
}

// ── Utility helpers ───────────────────────────────────────────────────────────

function priorityColor(priority: number): string {
  if (priority >= 8) return "text-red-500";
  if (priority >= 5) return "text-amber-500";
  if (priority >= 3) return "text-blue-500";
  return "text-muted-foreground";
}

function priorityLabel(priority: number): string {
  if (priority >= 8) return "P0";
  if (priority >= 5) return "P1";
  if (priority >= 3) return "P2";
  return "P3";
}

function agentInitials(name: string): string {
  return name
    .split(/[-_\s]/)
    .map((w) => w[0] ?? "")
    .join("")
    .toUpperCase()
    .slice(0, 2);
}

function isOverdue(due_at: string | null | undefined, nowMs: number | null): boolean {
  if (!due_at || nowMs == null) return false;
  const dueMs = new Date(due_at).getTime();
  return Number.isFinite(dueMs) && dueMs < nowMs;
}

function formatDue(due_at?: string | null, includeTime = false): string {
  if (!due_at) return "";
  const d = new Date(due_at);
  if (Number.isNaN(d.getTime())) return due_at;
  const iso = d.toISOString();
  if (!includeTime) return iso.slice(0, 10);
  return `${iso.slice(0, 10)} ${iso.slice(11, 16)} UTC`;
}

// ── Run status indicator ──────────────────────────────────────────────────────

function RunStatusDot({ status }: { status?: string | null }) {
  if (!status || status === "idle") return null;
  if (status === "running") return <Loader2 className="w-3 h-3 text-blue-400 animate-spin" />;
  if (status === "success") return <CheckCircle2 className="w-3 h-3 text-emerald-400" />;
  if (status === "error" || status === "failed")
    return <AlertCircle className="w-3 h-3 text-red-400" />;
  return <Circle className="w-3 h-3 text-muted-foreground" />;
}

// ── Task card ─────────────────────────────────────────────────────────────────

function TaskCard({
  task,
  agents,
  nowMs,
  onDragStart,
  onClick,
  draggable = true,
  showAttentionReason = false,
}: {
  task: BoardTask;
  agents: BoardAgent[];
  nowMs: number | null;
  onDragStart: (e: React.DragEvent, taskId: string) => void;
  onClick: (task: BoardTask) => void;
  draggable?: boolean;
  showAttentionReason?: boolean;
}) {
  const assignee = useMemo(
    () => agents.find((a) => a.name === task.owner_persona || a.id === task.owner_persona),
    [agents, task.owner_persona],
  );

  const overdue = isOverdue(task.due_at, nowMs);
  const pri = task.priority ?? 0;

  return (
    <div
      draggable={draggable}
      onDragStart={(e) => draggable && onDragStart(e, task.id)}
      onClick={() => onClick(task)}
      className={cn(
        "group relative bg-background border border-border rounded-lg p-3 cursor-pointer",
        "hover:border-ring/40 hover:bg-accent/50 transition-all select-none",
        "active:scale-[0.98] active:shadow-lg",
      )}
    >
      {/* Top row: display number + priority + run status */}
      <div className="flex items-center justify-between mb-2">
        <div className="flex items-center gap-1.5">
          {task.display_number != null && (
            <span className="text-[10px] font-mono text-muted-foreground">
              #{task.display_number}
            </span>
          )}
          <span className={cn("text-[10px] font-bold", priorityColor(pri))}>
            {priorityLabel(pri)}
          </span>
        </div>
        <div className="flex items-center gap-1">
          {task.requires_human && (
            <span title="Requires human review">
              <User className="w-3 h-3 text-amber-400" />
            </span>
          )}
          <RunStatusDot status={task.run_status} />
        </div>
      </div>

      {/* Title */}
      <p className="text-[13px] text-foreground font-medium leading-snug line-clamp-2 mb-2">
        {task.title}
      </p>

      {/* Bottom row: agent chip + due date */}
      <div className="flex items-center justify-between mt-1">
        <div className="flex items-center gap-1.5">
          {assignee ? (
            <div className="flex items-center gap-1">
              <div className="w-5 h-5 rounded-full bg-accent border border-border flex items-center justify-center">
                <span className="text-[9px] font-bold text-foreground">
                  {agentInitials(assignee.name)}
                </span>
              </div>
              <span className="text-[10px] text-muted-foreground truncate max-w-[80px]">
                {assignee.name}
              </span>
            </div>
          ) : task.owner_persona ? (
            <div className="flex items-center gap-1">
              <Bot className="w-3 h-3 text-muted-foreground" />
              <span className="text-[10px] text-muted-foreground truncate max-w-[80px]">
                {task.owner_persona}
              </span>
            </div>
          ) : null}
        </div>

        {task.due_at && (
          <div
            className={cn(
              "flex items-center gap-0.5 text-[10px]",
              overdue ? "text-red-500" : "text-muted-foreground",
            )}
          >
            {overdue ? <AlertCircle className="w-2.5 h-2.5" /> : <Clock className="w-2.5 h-2.5" />}
            {formatDue(task.due_at)}
          </div>
        )}
      </div>

      {/* Checked-out indicator */}
      {task.checked_out_by && (
        <div className="mt-1.5 flex items-center gap-1">
          <Timer className="w-2.5 h-2.5 text-emerald-400" />
          <span className="text-[9px] text-emerald-400/70">{task.checked_out_by}</span>
        </div>
      )}

      {/* Why this card is in this attention column */}
      {showAttentionReason && task.attention_reason && (
        <p className="mt-1.5 text-[10px] text-muted-foreground italic">{task.attention_reason}</p>
      )}
    </div>
  );
}

// ── Column ────────────────────────────────────────────────────────────────────

function KanbanColumn({
  col,
  tasks,
  agents,
  nowMs,
  isDropTarget,
  onDragOver,
  onDragLeave,
  onDrop,
  onDragStart,
  onCardClick,
}: {
  col: (typeof COLUMNS)[number];
  tasks: BoardTask[];
  agents: BoardAgent[];
  nowMs: number | null;
  isDropTarget: boolean;
  onDragOver: (e: React.DragEvent, state: string) => void;
  onDragLeave: () => void;
  onDrop: (e: React.DragEvent, toState: string) => void;
  onDragStart: (e: React.DragEvent, taskId: string) => void;
  onCardClick: (task: BoardTask) => void;
}) {
  const columnStyle: React.CSSProperties & { "--col-color": string } = { "--col-color": col.color };
  return (
    <div
      className={cn(
        "flex flex-col flex-shrink-0 w-[240px] rounded-xl transition-all",
        "bg-card border",
        isDropTarget
          ? "border-[color:var(--col-color)] shadow-[0_0_0_1px_var(--col-color)]"
          : "border-border",
      )}
      style={columnStyle}
      onDragOver={(e) => onDragOver(e, col.state)}
      onDragLeave={onDragLeave}
      onDrop={(e) => onDrop(e, col.state)}
    >
      {/* Column header */}
      <div className="flex items-center justify-between px-3 py-2.5 border-b border-border">
        <div className="flex items-center gap-2">
          <div
            className="w-2 h-2 rounded-full flex-shrink-0"
            style={{ backgroundColor: col.color }}
          />
          <span className="text-[12px] font-semibold text-foreground">{col.label}</span>
        </div>
        <Badge
          variant="secondary"
          className="text-[10px] h-4 px-1.5 bg-muted text-muted-foreground border-0"
        >
          {tasks.length}
        </Badge>
      </div>

      {/* Cards */}
      <div
        className={cn(
          "flex-1 overflow-y-auto p-2 space-y-2 min-h-[120px]",
          isDropTarget && "bg-[color:var(--col-color)]/5 rounded-b-xl",
        )}
        style={columnStyle}
      >
        {tasks.map((task) => (
          <TaskCard
            key={task.id}
            task={task}
            agents={agents}
            nowMs={nowMs}
            onDragStart={onDragStart}
            onClick={onCardClick}
          />
        ))}
        {tasks.length === 0 && (
          <p className="text-[11px] text-muted-foreground/70 text-center py-6">No tasks</p>
        )}
      </div>
    </div>
  );
}

// ── Attention column ──────────────────────────────────────────────────────────
//
// No drag-and-drop: attention is derived server-side from durable facts, so
// there is nothing to write when a card "moves" — it moves by the facts
// changing. Cards still open the detail drawer.

function AttentionColumnView({
  col,
  tasks,
  agents,
  nowMs,
  onCardClick,
}: {
  col: (typeof ATTENTION_COLUMNS)[number];
  tasks: BoardTask[];
  agents: BoardAgent[];
  nowMs: number | null;
  onCardClick: (task: BoardTask) => void;
}) {
  return (
    <div className="flex flex-col flex-shrink-0 w-[240px] rounded-xl bg-card border border-border">
      <div className="flex items-center justify-between px-3 py-2.5 border-b border-border">
        <div className="flex items-center gap-2">
          <div
            className="w-2 h-2 rounded-full flex-shrink-0"
            style={{ backgroundColor: col.color }}
          />
          <span className="text-[12px] font-semibold text-foreground">{col.label}</span>
        </div>
        <Badge
          variant="secondary"
          className="text-[10px] h-4 px-1.5 bg-muted text-muted-foreground border-0"
        >
          {tasks.length}
        </Badge>
      </div>
      <div className="flex-1 overflow-y-auto p-2 space-y-2 min-h-[120px]">
        {tasks.map((task) => (
          <TaskCard
            key={task.id}
            task={task}
            agents={agents}
            nowMs={nowMs}
            onDragStart={() => {}}
            onClick={onCardClick}
            draggable={false}
            showAttentionReason
          />
        ))}
        {tasks.length === 0 && (
          <p className="text-[11px] text-muted-foreground/70 text-center py-6">
            {col.id === "needs_you" ? "Nothing needs you" : "Nothing here"}
          </p>
        )}
      </div>
    </div>
  );
}

// ── Task detail drawer ────────────────────────────────────────────────────────

function TaskDetailDrawer({
  task,
  agents,
  nowMs,
  onClose,
  onMove,
}: {
  task: BoardTask | null;
  agents: BoardAgent[];
  nowMs: number | null;
  onClose: () => void;
  onMove: (taskId: string, toState: string) => void;
}) {
  if (!task) return null;

  const assignee = agents.find((a) => a.name === task.owner_persona || a.id === task.owner_persona);

  return (
    <div
      className="fixed inset-0 z-50 flex justify-end"
      onClick={(e) => e.target === e.currentTarget && onClose()}
    >
      <div className="absolute inset-0 bg-black/40 backdrop-blur-sm" onClick={onClose} />
      <div className="relative w-[400px] h-full bg-card border-l border-border flex flex-col overflow-hidden z-10">
        <div className="flex items-center justify-between px-4 py-3 border-b border-border">
          <div className="flex items-center gap-2">
            {task.display_number != null && (
              <span className="text-xs font-mono text-muted-foreground">
                #{task.display_number}
              </span>
            )}
            <span className={cn("text-xs font-bold", priorityColor(task.priority ?? 0))}>
              {priorityLabel(task.priority ?? 0)}
            </span>
          </div>
          <button
            onClick={onClose}
            className="text-muted-foreground hover:text-foreground text-lg leading-none"
          >
            ×
          </button>
        </div>

        <div className="flex-1 overflow-y-auto p-4 space-y-4">
          <h2 className="text-base font-semibold text-foreground leading-snug">{task.title}</h2>

          {/* State selector */}
          <div>
            <p className="text-[10px] text-muted-foreground uppercase tracking-wide mb-1.5">
              Move to
            </p>
            <div className="flex flex-wrap gap-1.5">
              {COLUMNS.map((col) => (
                <button
                  key={col.id}
                  disabled={task.state === col.state}
                  onClick={() => onMove(task.id, col.state)}
                  className={cn(
                    "px-2.5 py-1 rounded text-[11px] font-medium transition-colors",
                    task.state === col.state
                      ? "bg-muted text-muted-foreground cursor-default"
                      : "bg-background text-foreground hover:bg-accent border border-border",
                  )}
                >
                  {col.label}
                </button>
              ))}
            </div>
          </div>

          {/* Metadata */}
          <div className="space-y-2 text-sm">
            <Row label="State">
              <span
                className="px-2 py-0.5 rounded text-[11px] font-medium"
                style={{
                  backgroundColor:
                    (COLUMNS.find((c) => c.state === task.state)?.color ?? "#6b7280") + "22",
                  color: COLUMNS.find((c) => c.state === task.state)?.color ?? "#6b7280",
                }}
              >
                {task.state}
              </span>
            </Row>

            {assignee && (
              <Row label="Assignee">
                <div className="flex items-center gap-1.5">
                  <div className="w-5 h-5 rounded-full bg-accent flex items-center justify-center">
                    <span className="text-[9px] font-bold text-foreground">
                      {agentInitials(assignee.name)}
                    </span>
                  </div>
                  <span className="text-foreground">{assignee.name}</span>
                  {assignee.title && (
                    <span className="text-muted-foreground text-xs">— {assignee.title}</span>
                  )}
                </div>
              </Row>
            )}

            {task.checked_out_by && (
              <Row label="Checked out by">
                <span className="text-emerald-400 text-xs">{task.checked_out_by}</span>
              </Row>
            )}

            {task.due_at && (
              <Row label="Due">
                <span
                  className={cn(
                    "text-xs",
                    isOverdue(task.due_at, nowMs) ? "text-red-500" : "text-muted-foreground",
                  )}
                >
                  {formatDue(task.due_at, true)}
                </span>
              </Row>
            )}

            {task.requires_human && (
              <Row label="Flag">
                <span className="text-amber-400 text-xs flex items-center gap-1">
                  <User className="w-3 h-3" /> Requires human review
                </span>
              </Row>
            )}
          </div>

          {/* Specification */}
          {task.specification && (
            <div>
              <p className="text-[10px] text-muted-foreground uppercase tracking-wide mb-1.5">
                Specification
              </p>
              <pre className="text-[12px] text-foreground whitespace-pre-wrap font-mono bg-muted rounded p-3 max-h-[300px] overflow-y-auto border border-border">
                {task.specification}
              </pre>
            </div>
          )}
          <TaskDecisionRecommendations taskId={task.id} />
        </div>
      </div>
    </div>
  );
}

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex items-start gap-2">
      <span className="text-[11px] text-muted-foreground w-24 flex-shrink-0 pt-0.5">{label}</span>
      <div className="flex-1">{children}</div>
    </div>
  );
}

// ── Main panel ────────────────────────────────────────────────────────────────

export function KanbanBoardPanel() {
  const { companyId } = useWorkspace();
  const apiBase = getConsoleApiBase();

  const { data, isLoading, isError, refetch, isFetching } = useBoardData(apiBase, companyId);
  const moveTask = useMoveTask(apiBase);

  const [view, setView] = useState<BoardView>("state");
  const [draggedTaskId, setDraggedTaskId] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<string | null>(null);
  const [selectedTask, setSelectedTask] = useState<BoardTask | null>(null);
  const [nowMs, setNowMs] = useState<number | null>(null);

  useEffect(() => {
    setNowMs(new Date().getTime());
  }, []);

  const handleDragStart = useCallback((e: React.DragEvent, taskId: string) => {
    setDraggedTaskId(taskId);
    e.dataTransfer.effectAllowed = "move";
  }, []);

  const handleDragOver = useCallback((e: React.DragEvent, state: string) => {
    e.preventDefault();
    e.dataTransfer.dropEffect = "move";
    setDropTarget(state);
  }, []);

  const handleDragLeave = useCallback(() => {
    setDropTarget(null);
  }, []);

  const handleDrop = useCallback(
    (e: React.DragEvent, toState: string) => {
      e.preventDefault();
      setDropTarget(null);
      if (!draggedTaskId) return;
      moveTask.mutate({ taskId: draggedTaskId, toState });
      setDraggedTaskId(null);
    },
    [draggedTaskId, moveTask],
  );

  const handleMove = useCallback(
    (taskId: string, toState: string) => {
      moveTask.mutate({ taskId, toState });
      setSelectedTask((prev) => (prev?.id === taskId ? { ...prev, state: toState } : prev));
    },
    [moveTask],
  );

  const agents = useMemo(() => data?.agents ?? [], [data]);

  // Attention grouping: pure presentation over the server-derived `attention`
  // field. A card with no derived value (older API) falls into "queued".
  const attentionGroups = useMemo(() => {
    const groups = new Map<string, BoardTask[]>(ATTENTION_COLUMNS.map((c) => [c.id, []]));
    for (const col of data?.columns ?? []) {
      for (const task of col.tasks) {
        (groups.get(task.attention ?? "queued") ?? groups.get("queued"))?.push(task);
      }
    }
    return groups;
  }, [data]);

  if (isLoading) {
    return (
      <div className="flex items-center justify-center h-full text-muted-foreground">
        <Loader2 className="w-5 h-5 animate-spin mr-2" />
        <span className="text-sm">Loading board…</span>
      </div>
    );
  }

  if (isError || !data) {
    return (
      <div className="flex flex-col items-center justify-center h-full gap-3">
        <AlertCircle className="w-6 h-6 text-red-400" />
        <p className="text-sm text-muted-foreground">Failed to load board</p>
        <Button size="sm" variant="ghost" onClick={() => refetch()}>
          Retry
        </Button>
      </div>
    );
  }

  return (
    <div className="flex flex-col h-full overflow-hidden bg-background">
      {/* Toolbar */}
      <div className="flex items-center justify-between px-4 py-2.5 border-b border-border flex-shrink-0">
        <div className="flex items-center gap-2">
          <h2 className="text-[13px] font-semibold text-foreground">Board</h2>
          <Badge
            variant="secondary"
            className="text-[10px] h-4 px-1.5 bg-muted text-muted-foreground border-0"
          >
            {data.total_tasks}
          </Badge>
          <div className="flex items-center rounded-md border border-border overflow-hidden ml-2">
            {(
              [
                ["state", "State"],
                ["attention", "Attention"],
              ] as const
            ).map(([id, label]) => (
              <button
                key={id}
                onClick={() => setView(id)}
                className={cn(
                  "px-2 py-0.5 text-[11px] font-medium transition-colors",
                  view === id
                    ? "bg-accent text-accent-foreground"
                    : "bg-transparent text-muted-foreground hover:text-foreground",
                )}
              >
                {label}
              </button>
            ))}
          </div>
        </div>

        <div className="flex items-center gap-2">
          {moveTask.isError && (
            <span className="text-[11px] text-red-400">
              {moveTask.error?.message ?? "Move failed"}
            </span>
          )}
          <button
            onClick={() => refetch()}
            disabled={isFetching}
            className="text-muted-foreground hover:text-foreground transition-colors"
            title="Refresh board"
          >
            <RefreshCw className={cn("w-3.5 h-3.5", isFetching && "animate-spin")} />
          </button>
        </div>
      </div>

      {/* Board */}
      <div className="flex-1 overflow-x-auto overflow-y-hidden">
        <div className="flex gap-3 p-4 h-full">
          {view === "state"
            ? COLUMNS.map((col) => {
                const colData = data.columns.find((c) => c.state === col.state);
                const tasks = colData?.tasks ?? [];
                return (
                  <KanbanColumn
                    key={col.id}
                    col={col}
                    tasks={tasks}
                    agents={agents}
                    nowMs={nowMs}
                    isDropTarget={dropTarget === col.state}
                    onDragOver={handleDragOver}
                    onDragLeave={handleDragLeave}
                    onDrop={handleDrop}
                    onDragStart={handleDragStart}
                    onCardClick={setSelectedTask}
                  />
                );
              })
            : ATTENTION_COLUMNS.map((col) => (
                <AttentionColumnView
                  key={col.id}
                  col={col}
                  tasks={attentionGroups.get(col.id) ?? []}
                  agents={agents}
                  nowMs={nowMs}
                  onCardClick={setSelectedTask}
                />
              ))}
        </div>
      </div>

      {/* Task detail drawer */}
      {selectedTask && (
        <TaskDetailDrawer
          task={selectedTask}
          agents={agents}
          nowMs={nowMs}
          onClose={() => setSelectedTask(null)}
          onMove={handleMove}
        />
      )}
    </div>
  );
}
