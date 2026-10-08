"use client";

import { useCallback, useEffect, useMemo, useState, type FormEvent, type ReactNode } from "react";
import {
  closestCorners,
  DndContext,
  DragOverlay,
  KeyboardSensor,
  PointerSensor,
  useDraggable,
  useDroppable,
  useSensor,
  useSensors,
  type DragEndEvent,
  type DragStartEvent,
} from "@dnd-kit/core";
import {
  AlertTriangle,
  BarChart3,
  CheckCircle2,
  Clock3,
  ExternalLink,
  GitBranch,
  Layers3,
  ListChecks,
  Loader2,
  Network,
  RefreshCw,
  SearchCheck,
  Sparkles,
  Tags,
} from "lucide-react";

import { Button } from "@/app/components/ui/button";
import { readKnownValue } from "@/app/lib/known-value";
import { Skeleton } from "@/app/components/ui/skeleton";
import { BeadCorrelationPanel } from "@/app/components/workspace/BeadCorrelationEvidence";
import { BeadBlockerExplanation } from "@/app/components/workspace/BeadBlockerExplanation";
import { explainBeadDependencies } from "@/app/lib/beads-blocker-explanation";
import { graphTruncationNotice, type GraphTruncation } from "@/app/lib/beads-graph-truncation";
import { BeadsFlowGraph } from "@/app/components/workspace/BeadsFlowGraph";
import { cn } from "@/app/lib/utils";
import { isBooleanValue, isNumberValue, isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

type JsonCommandResult = {
  ok: boolean;
  command: string;
  duration_ms: number;
  status?: number | null;
  data?: JsonValue;
  error?: string;
  stderr?: string;
  raw?: string;
};

type CommandSpec = {
  key: string;
  label: string;
  area: "core" | "graph" | "planning" | "labels" | "history" | "forecast" | "exports" | "system";
  command: string;
  required: boolean;
};

type ReputationSnapshot = {
  query: string;
  available: boolean;
  score: number | null;
  verdict: string;
  reasons: string[];
  route: "ready" | "review" | "approval";
  error?: string;
};

type BeadsRuntimeCompatibility = {
  installed_version: string | null;
  raw_version: string | null;
  reference_version: string;
  reference_commit: string;
  command_contract_version: string;
  available_upstream_commands: string[];
  missing_upstream_commands: string[];
  upgrade_recommended: boolean;
  notes: string[];
};

type BeadsGraphStats = {
  node_count: number;
  edge_count: number;
  unique_relation_count: number;
  orphan_node_count: number;
  command_count: number;
  command_ready_count: number;
  relation_counts?: Record<string, number>;
  export_formats?: string[];
};

type BeadsGraphProjection = {
  truncation?: GraphTruncation;
  source: "bv-robot-graph" | "fallback";
  nodes: Array<{
    id: string;
    label: string;
    attributes?: Record<string, string | number | boolean | null | undefined>;
  }>;
  edges: Array<{
    from: string;
    to: string;
    relation: string;
    attributes?: Record<string, string | number | boolean | null | undefined>;
  }>;
  topological_order?: string[];
  metric_summary?: Record<string, string | number | boolean | string[]>;
};

type BeadsGraphNode = BeadsGraphProjection["nodes"][number];
type BeadsViewerSnapshot = {
  schema: string;
  generated_at: string;
  cwd: string;
  mode?: string;
  runtime?: BeadsRuntimeCompatibility;
  loaded_command_count?: number;
  command_specs?: CommandSpec[];
  commands: Record<string, JsonCommandResult>;
  graph_export?: {
    formats?: string[];
    stats?: BeadsGraphStats;
    projection?: BeadsGraphProjection;
  };
  reputation?: Record<string, ReputationSnapshot>;
  reputation_routing?: {
    approval: string[];
    review: string[];
    ready: string[];
  };
};

type BeadsActionResult = {
  schema?: string;
  generated_at?: string;
  result?: JsonCommandResult & { action?: string };
  error?: string;
};

type BeadRow = {
  id?: string;
  title?: string;
  status?: string;
  priority?: number;
  issue_type?: string;
  parent_id?: string;
  epic?: string;
  labels?: string[];
  score?: number;
  reasons?: string[];
  action?: string;
  claim_command?: string;
  show_command?: string;
  reputation?: ReputationSnapshot;
};

type TabId =
  | "overview"
  | "board"
  | "ready"
  | "planning"
  | "graph"
  | "labels"
  | "history"
  | "forecast"
  | "alerts"
  | "exports"
  | "raw";

const TAB_DEFS: Array<{ id: TabId; label: string; icon: ReactNode }> = [
  { id: "overview", label: "Overview", icon: <Sparkles className="size-3.5" /> },
  { id: "board", label: "Board", icon: <GitBranch className="size-3.5" /> },
  { id: "ready", label: "Ready", icon: <ListChecks className="size-3.5" /> },
  { id: "planning", label: "Planning", icon: <Layers3 className="size-3.5" /> },
  { id: "graph", label: "Graph", icon: <Network className="size-3.5" /> },
  { id: "labels", label: "Labels", icon: <Tags className="size-3.5" /> },
  { id: "history", label: "History", icon: <Clock3 className="size-3.5" /> },
  { id: "forecast", label: "Forecast", icon: <BarChart3 className="size-3.5" /> },
  { id: "alerts", label: "Alerts", icon: <AlertTriangle className="size-3.5" /> },
  { id: "exports", label: "Exports", icon: <ExternalLink className="size-3.5" /> },
  { id: "raw", label: "Robot feeds", icon: <SearchCheck className="size-3.5" /> },
];

const BV_PARITY = [
  ["Ready work", "`br ready --json` plus `bv -robot-next` for claimable work."],
  ["Triage", "`bv -robot-triage` for top picks, quick wins, blockers, and health counts."],
  ["Graph", "`bv -robot-graph` projection, local SVG map, and full upstream ForceGraph export."],
  ["Capabilities", "`br capabilities` exposes the upstream robot contract when br is upgraded."],
  ["Coordination", "`br coordination status` turns stale claims and stranded work into evidence."],
  ["Gates", "`br gate` records pass/fail review evidence directly on a bead."],
  ["Exports", "JSON, stats, DOT, CSV, Mermaid, SVG, and upstream BV HTML."],
] as const;

function asRecord<T>(value: T): JsonObject | null {
  return isRecordValue(value) ? value : null;
}

function asArray<T>(value: T): JsonValue[] {
  return Array.isArray(value) ? value : [];
}

function asString<T>(value: T): string | undefined {
  return isStringValue(value) && value.trim() ? value : undefined;
}

function asNumber<T>(value: T): number | undefined {
  if (isNumberValue(value) && Number.isFinite(value)) return value;
  if (isStringValue(value) && value.trim()) {
    const parsed = Number(value);
    if (Number.isFinite(parsed)) return parsed;
  }
  return undefined;
}

function uniqueStrings(values: Array<string | undefined>): string[] {
  return Array.from(new Set(values.filter((value): value is string => Boolean(value)))).sort((a, b) => a.localeCompare(b));
}

function attrString(node: BeadsGraphNode, key: string): string | undefined {
  const value = node.attributes?.[key];
  if (isStringValue(value) && value.trim()) return value.trim();
  if (isNumberValue(value) && Number.isFinite(value)) return String(value);
  if (isBooleanValue(value)) return String(value);
  return undefined;
}

function attrNumber(node: BeadsGraphNode, key: string): number {
  return asNumber(node.attributes?.[key]) ?? 0;
}

function summaryArray(summary: BeadsGraphProjection["metric_summary"] | undefined, key: string): string[] {
  const value = summary?.[key];
  return Array.isArray(value) ? value.filter((item): item is string => isStringValue(item)) : [];
}

function summaryScalar(summary: BeadsGraphProjection["metric_summary"] | undefined, key: string): string | number | boolean | undefined {
  const value = summary?.[key];
  return Array.isArray(value) ? undefined : value;
}

function command(snapshot: BeadsViewerSnapshot | null, key: string): JsonCommandResult | undefined {
  return snapshot?.commands?.[key];
}

function commandData(snapshot: BeadsViewerSnapshot | null, key: string): JsonValue | undefined {
  return command(snapshot, key)?.data;
}

function commandHealth(result?: JsonCommandResult): "ready" | "blocked" | "missing" {
  if (!result) return "missing";
  return result.ok ? "ready" : "blocked";
}

function scoreLabel(score?: number): string {
  return isNumberValue(score) ? score.toFixed(3) : "n/a";
}

function reputationLabel(rep?: ReputationSnapshot): string {
  if (!rep) return "rep n/a";
  const score = isNumberValue(rep.score) ? rep.score.toFixed(2) : "n/a";
  return `rep ${score} / ${rep.route}`;
}

function reputationTone(rep?: ReputationSnapshot): string {
  if (!rep) return "border-admin-border text-muted-foreground";
  if (rep.route === "approval") return "border-red-500/30 bg-red-500/5 text-red-300";
  if (rep.route === "review") return "border-amber-500/30 bg-amber-500/5 text-amber-300";
  return "border-emerald-500/30 bg-emerald-500/5 text-emerald-300";
}

function toBeadRow<T>(value: T): BeadRow {
  const row = asRecord(value) ?? {};
  return {
    id: asString(row.id ?? row.bead ?? row.bead_id ?? row.task_id),
    title: asString(row.title ?? row.summary ?? row.name ?? row.description),
    status: asString(row.status),
    priority: asNumber(row.priority),
    issue_type: asString(row.issue_type ?? row.type),
    parent_id: asString(row.parent_id ?? row.parent ?? row.parent_bead ?? row.epic_id),
    epic: asString(row.epic ?? row.epic_name ?? row.project ?? row.track),
    labels: asArray(row.labels).filter((label): label is string => isStringValue(label)),
    score: asNumber(row.score ?? row.confidence ?? row.rank),
    reasons: asArray(row.reasons).filter((reason): reason is string => isStringValue(reason)),
    action: asString(row.action ?? row.recommendation),
    claim_command: asString(row.claim_command),
    show_command: asString(row.show_command),
  };
}

function collectRows<T>(value: T, limit = 24): BeadRow[] {
  const rows: BeadRow[] = [];
  const seen = new Set<string>();

  function visit(item: T | JsonValue) {
    if (!item || rows.length >= limit) return;
    if (Array.isArray(item)) {
      for (const child of item) visit(child);
      return;
    }
    const record = asRecord(item);
    if (!record) return;
    const id = asString(record.id ?? record.bead ?? record.bead_id ?? record.task_id);
    const title = asString(record.title ?? record.summary ?? record.name ?? record.description);
    const key = `${id ?? "item"}:${title ?? ""}`;
    if ((id || title) && !seen.has(key)) {
      seen.add(key);
      rows.push(toBeadRow(record));
    }
    for (const child of Object.values(record)) visit(child);
  }

  visit(value);
  return rows;
}

function withReputation(row: BeadRow, snapshot: BeadsViewerSnapshot | null): BeadRow {
  if (!row.id) return row;
  return { ...row, reputation: snapshot?.reputation?.[row.id] };
}

type AnalyticsBucket = {
  labelLoad: Array<{ label: string; count: number }>;
  prioritySpread: Array<{ priority: string; count: number }>;
  blockerCount: number;
};

type HistoryEvent = {
  id: string;
  title: string;
  at?: string;
  author?: string;
  kind?: string;
  bead?: string;
};

type EpicProgress = {
  id: string;
  total: number;
  done: number;
  blocked: number;
};

function buildAnalytics(rows: BeadRow[]): AnalyticsBucket {
  const labelCounts = new Map<string, number>();
  const priorityCounts = new Map<string, number>();
  let blockerCount = 0;

  for (const row of rows) {
    for (const label of row.labels ?? []) labelCounts.set(label, (labelCounts.get(label) ?? 0) + 1);
    const priority = row.priority == null ? "none" : `P${row.priority}`;
    priorityCounts.set(priority, (priorityCounts.get(priority) ?? 0) + 1);
    const text = `${row.status ?? ""} ${row.issue_type ?? ""} ${row.title ?? ""}`.toLowerCase();
    if (text.includes("block")) blockerCount += 1;
  }

  return {
    labelLoad: Array.from(labelCounts, ([label, count]) => ({ label, count })).sort((a, b) => b.count - a.count).slice(0, 8),
    prioritySpread: Array.from(priorityCounts, ([priority, count]) => ({ priority, count })).sort((a, b) => a.priority.localeCompare(b.priority)),
    blockerCount,
  };
}

function collectHistoryEvents(value: JsonValue | undefined, limit = 18): HistoryEvent[] {
  const events: HistoryEvent[] = [];
  const seen = new Set<string>();

  function visit(item: JsonValue | undefined) {
    if (!item || events.length >= limit) return;
    if (Array.isArray(item)) {
      for (const child of item) visit(child);
      return;
    }

    const record = asRecord(item);
    if (!record) return;
    const id = asString(record.id ?? record.hash ?? record.commit ?? record.sha ?? record.bead ?? record.bead_id);
    const title = asString(record.title ?? record.summary ?? record.message ?? record.subject ?? record.description);
    const key = `${id ?? "event"}:${title ?? ""}`;
    if ((id || title) && !seen.has(key)) {
      seen.add(key);
      events.push({
        id: id ?? `event-${events.length + 1}`,
        title: title ?? "History event",
        at: asString(record.date ?? record.time ?? record.timestamp ?? record.created_at ?? record.updated_at),
        author: asString(record.author ?? record.actor ?? record.user),
        kind: asString(record.kind ?? record.type ?? record.event ?? record.action),
        bead: asString(record.bead ?? record.bead_id ?? record.task_id),
      });
    }

    for (const child of Object.values(record)) visit(child);
  }

  visit(value);
  return events;
}

function buildEpicProgress(rows: BeadRow[], projection?: BeadsGraphProjection): EpicProgress[] {
  const groups = new Map<string, EpicProgress>();
  const add = (epic: string | undefined, status: string | undefined) => {
    if (!epic) return;
    const current = groups.get(epic) ?? { id: epic, total: 0, done: 0, blocked: 0 };
    current.total += 1;
    const normalized = String(status ?? "").toLowerCase();
    if (normalized.includes("done") || normalized.includes("closed") || normalized.includes("complete")) current.done += 1;
    if (normalized.includes("block")) current.blocked += 1;
    groups.set(epic, current);
  };

  for (const row of rows) add(row.epic ?? row.parent_id, row.status);
  for (const node of projection?.nodes ?? []) {
    add(attrString(node, "epic") ?? attrString(node, "epic_id") ?? attrString(node, "parent") ?? attrString(node, "parent_id"), attrString(node, "status"));
  }

  return Array.from(groups.values()).sort((a, b) => b.total - a.total).slice(0, 8);
}

function mergeSnapshots(previous: BeadsViewerSnapshot | null, next: BeadsViewerSnapshot): BeadsViewerSnapshot {
  if (!previous) return next;
  return {
    ...previous,
    ...next,
    command_specs: next.command_specs ?? previous.command_specs,
    commands: { ...previous.commands, ...next.commands },
    graph_export: next.graph_export?.projection ? next.graph_export : previous.graph_export ?? next.graph_export,
    reputation: { ...previous.reputation, ...next.reputation },
    reputation_routing: next.reputation_routing ?? previous.reputation_routing,
  };
}

function CommandBadge({ command: result }: { command?: JsonCommandResult }) {
  const status = commandHealth(result);
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 font-mono text-[10px] uppercase",
        status === "ready" && "border-emerald-500/25 text-emerald-300",
        status === "blocked" && "border-red-500/25 text-red-300",
        status === "missing" && "border-admin-border text-muted-foreground",
      )}
    >
      {status === "ready" ? <CheckCircle2 className="size-3" /> : <AlertTriangle className="size-3" />}
      {status}
    </span>
  );
}

function SummaryStrip({ items }: { items: Array<{ label: string; value: string | number; detail?: string }> }) {
  return (
    <section className="grid grid-cols-2 overflow-hidden rounded-lg border border-admin-border bg-card sm:grid-cols-3 xl:grid-cols-6">
      {items.map((item) => (
        <div key={item.label} className="border-b border-r border-admin-border px-3 py-2 last:border-r-0 sm:[&:nth-child(n+4)]:border-b-0 xl:border-b-0">
          <p className="truncate text-[11px] text-muted-foreground">{item.label}</p>
          <div className="mt-1 flex items-baseline gap-2">
            <span className="font-mono text-base text-foreground">{item.value}</span>
            {item.detail ? <span className="truncate text-[10px] text-muted-foreground">{item.detail}</span> : null}
          </div>
        </div>
      ))}
    </section>
  );
}

function MiniTag({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <span className={cn("inline-flex min-w-0 max-w-full items-center rounded-md border border-admin-border px-1.5 py-0.5 text-[10px] text-muted-foreground", className)}>
      {children}
    </span>
  );
}

function BeadList({ title, rows, empty }: { title: string; rows: BeadRow[]; empty: string }) {
  return (
    <section className="min-w-0 overflow-hidden rounded-lg border border-admin-border bg-card">
      <div className="flex min-w-0 items-center justify-between gap-3 border-b border-admin-border px-3 py-2.5">
        <h2 className="min-w-0 truncate text-sm font-medium text-foreground">{title}</h2>
        <MiniTag>{rows.length}</MiniTag>
      </div>
      <div className="h-[330px] max-w-full overflow-y-auto">
        {rows.length === 0 ? (
          <p className="px-3 py-4 text-sm text-muted-foreground">{empty}</p>
        ) : (
          <div className="min-w-0 divide-y divide-admin-border">
            {rows.map((row, index) => (
              <article key={`${row.id ?? "bead"}-${index}`} className="min-w-0 px-3 py-3 hover:bg-muted/30">
                <div className="flex min-w-0 items-start gap-2 sm:gap-3">
                  <span className="mt-0.5 w-16 shrink-0 truncate rounded-md border border-admin-border bg-background px-2 py-1 font-mono text-[10px] text-foreground">
                    {row.id ?? "item"}
                  </span>
                  <div className="min-w-0 flex-1 overflow-hidden">
                    <p className="truncate text-sm font-medium text-foreground">{row.title ?? "Untitled bead"}</p>
                    <div className="mt-2 flex flex-wrap items-center gap-1.5">
                      {row.status ? <MiniTag>{row.status}</MiniTag> : null}
                      {row.priority != null ? <MiniTag className="border-amber-500/30 text-amber-300">P{row.priority}</MiniTag> : null}
                      {row.issue_type ? <MiniTag>{row.issue_type}</MiniTag> : null}
                      {row.reputation ? <MiniTag className={reputationTone(row.reputation)}>{reputationLabel(row.reputation)}</MiniTag> : null}
                      {row.labels?.slice(0, 4).map((label) => (
                        <MiniTag key={label} className="max-w-[7rem] truncate sm:max-w-36">{label}</MiniTag>
                      ))}
                    </div>
                    {row.action ? <p className="mt-2 break-words text-xs leading-relaxed text-muted-foreground">{row.action}</p> : null}
                    {row.claim_command || row.show_command ? (
                      <p className="mt-2 break-all font-mono text-[10px] text-muted-foreground">
                        {[row.claim_command, row.show_command].filter(Boolean).join(" / ")}
                      </p>
                    ) : null}
                  </div>
                  <span className="shrink-0 font-mono text-[11px] text-muted-foreground">{scoreLabel(row.score)}</span>
                </div>
              </article>
            ))}
          </div>
        )}
      </div>
    </section>
  );
}

const BOARD_STATUSES = [
  ["open", "Open"],
  ["in_progress", "In Progress"],
  ["blocked", "Blocked"],
  ["closed", "Closed"],
] as const;

type BoardStatus = (typeof BOARD_STATUSES)[number][0];

function isBoardStatus<T>(value: T): value is T & BoardStatus {
  return isStringValue(value) && BOARD_STATUSES.some(([status]) => status === value);
}

function normalizeBoardStatus(status?: string): BoardStatus {
  const normalized = String(status ?? "").toLowerCase();
  if (normalized.includes("progress") || normalized.includes("claim")) return "in_progress";
  if (normalized.includes("block")) return "blocked";
  if (normalized.includes("closed") || normalized.includes("done") || normalized.includes("complete")) return "closed";
  return "open";
}

function boardTone(status: BoardStatus): string {
  if (status === "blocked") return "border-red-500/25 bg-red-500/5";
  if (status === "in_progress") return "border-amber-500/25 bg-amber-500/5";
  if (status === "closed") return "border-emerald-500/25 bg-emerald-500/5";
  return "border-blue-500/25 bg-blue-500/5";
}

function DraggableBeadCard({ row, active }: { row: BeadRow; active?: boolean }) {
  const { attributes, listeners, setNodeRef, transform, isDragging } = useDraggable({ id: row.id ?? "" });
  const style = transform ? { transform: `translate3d(${transform.x}px, ${transform.y}px, 0)` } : undefined;

  return (
    <article
      ref={setNodeRef}
      style={style}
      {...listeners}
      {...attributes}
      className={cn(
        "rounded-md border border-admin-border bg-card p-3 shadow-sm transition",
        "cursor-grab active:cursor-grabbing",
        (isDragging || active) && "opacity-70 ring-1 ring-foreground/30",
      )}
    >
      <div className="flex items-center gap-2">
        <span className="min-w-0 truncate font-mono text-[10px] text-muted-foreground">{row.id ?? "bead"}</span>
        {row.priority != null ? <MiniTag className="ml-auto border-amber-500/30 text-amber-300">P{row.priority}</MiniTag> : null}
      </div>
      <p className="mt-2 line-clamp-2 text-sm font-medium leading-snug text-foreground">{row.title ?? "Untitled bead"}</p>
      <div className="mt-2 flex flex-wrap gap-1.5">
        {row.issue_type ? <MiniTag>{row.issue_type}</MiniTag> : null}
        {(row.labels ?? []).slice(0, 2).map((label) => (
          <MiniTag key={label} className="max-w-28 truncate">{label}</MiniTag>
        ))}
      </div>
    </article>
  );
}

function BeadsBoardColumn({
  status,
  label,
  rows,
}: {
  status: BoardStatus;
  label: string;
  rows: BeadRow[];
}) {
  const { setNodeRef, isOver } = useDroppable({ id: status });

  return (
    <section className="min-w-[17rem] flex-1">
      <div className={cn("rounded-t-md border px-3 py-2", boardTone(status))}>
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-xs font-medium text-foreground">{label}</h3>
          <MiniTag>{rows.length}</MiniTag>
        </div>
      </div>
      <div
        ref={setNodeRef}
        className={cn(
          "min-h-[28rem] space-y-2 rounded-b-md border border-admin-border border-t-0 bg-background p-2 transition-colors",
          isOver && "bg-muted/50 ring-1 ring-foreground/20",
        )}
      >
        {rows.length === 0 ? (
          <p className="rounded-md border border-dashed border-admin-border px-3 py-8 text-center text-xs text-muted-foreground">No beads</p>
        ) : (
          rows.map((row) => <DraggableBeadCard key={row.id} row={row} />)
        )}
      </div>
    </section>
  );
}

function BeadsKanbanBoard({
  rows,
  busy,
  onRun,
}: {
  rows: BeadRow[];
  busy: boolean;
  onRun: (payload: JsonObject) => Promise<void>;
}) {
  const [activeId, setActiveId] = useState<string | null>(null);
  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 8 } }),
    useSensor(KeyboardSensor),
  );
  const boardRows = useMemo(() => rows.filter((row) => row.id), [rows]);
  const grouped = useMemo(() => {
    const groups = {
      open: new Array<BeadRow>(),
      in_progress: new Array<BeadRow>(),
      blocked: new Array<BeadRow>(),
      closed: new Array<BeadRow>(),
    } satisfies Record<BoardStatus, BeadRow[]>;
    for (const row of boardRows) groups[normalizeBoardStatus(row.status)].push(row);
    return groups;
  }, [boardRows]);
  const activeRow = activeId ? boardRows.find((row) => row.id === activeId) : undefined;

  const handleDragStart = (event: DragStartEvent) => {
    setActiveId(String(event.active.id));
  };

  const handleDragEnd = async (event: DragEndEvent) => {
    setActiveId(null);
    const issueId = String(event.active.id);
    const nextStatus = String(event.over?.id ?? "");
    if (!issueId || !isBoardStatus(nextStatus)) return;
    const row = boardRows.find((item) => item.id === issueId);
    if (!row || normalizeBoardStatus(row.status) === nextStatus) return;
    await onRun({ action: "update", id: issueId, status: nextStatus });
  };

  return (
    <section className="rounded-lg border border-admin-border bg-card">
      <div className="flex flex-wrap items-center gap-2 border-b border-admin-border px-3 py-2.5">
        <div>
          <h2 className="text-sm font-medium text-foreground">Kanban board</h2>
          <p className="text-xs text-muted-foreground">Drag a bead between columns to update its status through the audited ledger action path.</p>
        </div>
        {busy ? <MiniTag className="ml-auto"><Loader2 className="mr-1 size-3 animate-spin" /> saving</MiniTag> : null}
      </div>
      <DndContext sensors={sensors} collisionDetection={closestCorners} onDragStart={handleDragStart} onDragEnd={handleDragEnd}>
        <div className="flex gap-3 overflow-x-auto p-3">
          {BOARD_STATUSES.map(([status, label]) => (
            <BeadsBoardColumn key={status} status={status} label={label} rows={grouped[status]} />
          ))}
        </div>
        <DragOverlay>{activeRow ? <DraggableBeadCard row={activeRow} active /> : null}</DragOverlay>
      </DndContext>
    </section>
  );
}

function JsonPanel({ title, command: result }: { title: string; command?: JsonCommandResult }) {
  const payload = result?.ok ? result.data : { error: result?.error ?? "missing", stderr: result?.stderr, raw: result?.raw };
  return (
    <section className="rounded-lg border border-admin-border bg-card">
      <div className="flex items-center gap-2 border-b border-admin-border px-3 py-2.5">
        <h2 className="text-sm font-medium text-foreground">{title}</h2>
        <CommandBadge command={result} />
        {result ? <span className="ml-auto font-mono text-[10px] text-muted-foreground">{result.duration_ms}ms</span> : null}
      </div>
      <div className="p-3">
        <p className="mb-2 truncate font-mono text-[10px] text-muted-foreground">{result?.command ?? "not loaded"}</p>
        <pre className="max-h-72 overflow-auto rounded-md border border-admin-border bg-background p-3 text-[11px] leading-relaxed text-muted-foreground">
          {JSON.stringify(payload, null, 2)}
        </pre>
      </div>
    </section>
  );
}

function nodeLabels(node: BeadsGraphNode): string[] {
  const labels = node.attributes?.labels ?? node.attributes?.label;
  if (Array.isArray(labels)) return labels.filter((label): label is string => isStringValue(label) && label.trim().length > 0);
  if (isStringValue(labels)) return labels.split(/[,\s]+/).map((label) => label.trim()).filter(Boolean);
  return [];
}

const BV_SIZE_METRICS = [
  ["pagerank", "PageRank"],
  ["betweenness", "Bottleneck"],
  ["eigenvector", "Influence"],
  ["critical_path_score", "Critical path"],
  ["total_degree", "Degree"],
  ["hub_score", "Hub"],
  ["authority_score", "Authority"],
] as const;

type SizeMetric = (typeof BV_SIZE_METRICS)[number][0];

function isSizeMetric<T>(value: T): value is T & SizeMetric {
  return isStringValue(value) && BV_SIZE_METRICS.some(([metric]) => metric === value);
}

const BV_DETAIL_METRICS = [
  ["pagerank", "PageRank", "Foundational dependency weight"],
  ["betweenness", "Betweenness", "Shortest-path traffic and bridge risk"],
  ["hub_score", "HITS hub", "Epic-style bead with many strong dependencies"],
  ["authority_score", "HITS authority", "Utility-style bead many others depend on"],
  ["critical_path_score", "Critical path", "Longest-chain impact / zero-slack work"],
  ["eigenvector", "Eigenvector", "Influence through important neighbors"],
  ["in_degree", "In degree", "Direct dependents"],
  ["out_degree", "Out degree", "Direct prerequisites"],
  ["topological_index", "Topo order", "Suggested execution order"],
  ["cycle_member", "Cycle", "Circular dependency membership"],
] as const;

function metricDisplay(value: string | number | boolean | null | undefined): string {
  if (isBooleanValue(value)) return value ? "yes" : "no";
  if (isNumberValue(value) && Number.isFinite(value)) return Number.isInteger(value) ? String(value) : value.toFixed(4);
  if (isStringValue(value) && value.trim()) return value;
  return "0";
}

function GraphPreview({ projection, stats, loading }: { projection?: BeadsGraphProjection; stats?: BeadsGraphStats; loading?: boolean }) {
  const graphNodes = projection?.nodes ?? [];
  const graphEdges = projection?.edges ?? [];
  const [statusFilter, setStatusFilter] = useState("all");
  const [labelFilter, setLabelFilter] = useState("all");
  const [priorityFilter, setPriorityFilter] = useState("all");
  const [relationFilter, setRelationFilter] = useState("all");
  const [clusterBy, setClusterBy] = useState<"topology" | "status" | "label">("topology");
  const [sizeMetric, setSizeMetric] = useState<(typeof BV_SIZE_METRICS)[number][0]>("pagerank");
  const [showRelationshipLabels, setShowRelationshipLabels] = useState(false);
  const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);
  const order = new Map((projection?.topological_order ?? []).map((id, index) => [id, index]));
  const statusOptions = uniqueStrings(graphNodes.map((node) => attrString(node, "status")));
  const labelOptions = uniqueStrings(graphNodes.flatMap(nodeLabels));
  const priorityOptions = uniqueStrings(graphNodes.map((node) => attrString(node, "priority")));
  const relationOptions = uniqueStrings(graphEdges.map((edge) => edge.relation));
  const nodes = graphNodes
    .filter((node) => statusFilter === "all" || attrString(node, "status") === statusFilter)
    .filter((node) => labelFilter === "all" || nodeLabels(node).includes(labelFilter))
    .filter((node) => priorityFilter === "all" || attrString(node, "priority") === priorityFilter)
    .slice(0, 42)
    .sort((a, b) => {
      if (clusterBy === "status") {
        const statusCompare = String(attrString(a, "status") ?? "").localeCompare(String(attrString(b, "status") ?? ""));
        if (statusCompare !== 0) return statusCompare;
      }
      if (clusterBy === "label") {
        const labelCompare = String(nodeLabels(a)[0] ?? "").localeCompare(String(nodeLabels(b)[0] ?? ""));
        if (labelCompare !== 0) return labelCompare;
      }
      const orderA = order.get(a.id) ?? Number.MAX_SAFE_INTEGER;
      const orderB = order.get(b.id) ?? Number.MAX_SAFE_INTEGER;
      if (orderA !== orderB) return orderA - orderB;
    return attrNumber(b, sizeMetric) - attrNumber(a, sizeMetric);
  });
  const nodeIds = new Set(nodes.map((node) => node.id));
  const edges = graphEdges
    .filter((edge) => nodeIds.has(edge.from) && nodeIds.has(edge.to))
    .filter((edge) => relationFilter === "all" || edge.relation === relationFilter)
    .slice(0, 96);
  const selectedNode = graphNodes.find((node) => node.id === selectedNodeId) ?? nodes[0];
  const dependencyExplanation = useMemo(() => selectedNode ? explainBeadDependencies(graphNodes, graphEdges, selectedNode.id, projection?.source ?? "fallback") : null, [graphNodes, graphEdges, selectedNode, projection?.source]);
  const truncationNotice = projection?.truncation ? graphTruncationNotice(projection.truncation) : "Projection completeness was not reported.";
  const selectedEdges = selectedNode ? edges.filter((edge) => edge.from === selectedNode.id || edge.to === selectedNode.id) : [];
  const relationSummary = Object.entries(stats?.relation_counts ?? {})
    .sort((a, b) => b[1] - a[1])
    .slice(0, 4)
    .map(([name, count]) => `${name} ${count}`)
    .join(" / ");
  const sourceLabel = projection?.source === "bv-robot-graph" ? "bv robot graph" : "fallback projection";
  const metricSummary = projection?.metric_summary;
  const computedMetrics = summaryArray(metricSummary, "computed_metrics");
  const missingMetrics = summaryArray(metricSummary, "missing_metrics");
  const intelligenceItems = [
    ["computed", `${computedMetrics.length}/9`, computedMetrics.length === 9 ? "All BV graph metrics are present." : `Missing: ${missingMetrics.join(", ") || "unknown"}`],
    ["density", metricDisplay(summaryScalar(metricSummary, "density")), "Project coupling health; high density means too much dependency coupling."],
    ["cycles", metricDisplay(summaryScalar(metricSummary, "cycle_count")), "Circular dependency count. Fix these before trusting topo order."],
    ["critical path", metricDisplay(summaryScalar(metricSummary, "critical_path_length")), "Longest dependency chain returned by BV."],
    ["top bridge", String(summaryScalar(metricSummary, "top_betweenness") || "none"), "Highest betweenness bead; likely a coordination bottleneck."],
    ["top hub", String(summaryScalar(metricSummary, "top_hub") || "none"), "HITS hub; likely an epic or aggregator bead."],
    ["top authority", String(summaryScalar(metricSummary, "top_authority") || "none"), "HITS authority; likely reusable infrastructure or utility work."],
    ["top keystone", String(summaryScalar(metricSummary, "top_critical_path") || "none"), "Highest critical-path bead."],
  ] as const;

  useEffect(() => {
    if (selectedNodeId && !graphNodes.some((node) => node.id === selectedNodeId)) setSelectedNodeId(null);
  }, [selectedNodeId, graphNodes]);

  return (
    <section className="rounded-lg border border-admin-border bg-card">
      <div className="flex flex-wrap items-center gap-2 border-b border-admin-border px-3 py-2.5">
        <div>
          <h2 className="text-sm font-medium text-foreground">Graph camera</h2>
          <p className="text-xs text-muted-foreground">Live beads dependency map from the BV projection.</p>
        </div>
        <div className="ml-auto flex flex-wrap items-center gap-2">
          <MiniTag>{stats?.node_count ?? nodes.length} nodes</MiniTag>
          <MiniTag>{stats?.edge_count ?? edges.length} edges</MiniTag>
          <Button type="button" variant="outline" size="sm" asChild>
            <a href="/api/beads-viewer?format=html&graph_preset=compact" target="_blank" rel="noreferrer">
              <ExternalLink className="size-3.5" />
              BV ForceGraph
            </a>
          </Button>
        </div>
      </div>

      <div className="grid gap-2 border-b border-admin-border px-3 py-2.5 md:grid-cols-3 xl:grid-cols-[repeat(6,minmax(0,1fr))_auto]">
        <label className="space-y-1 text-[11px] text-muted-foreground">
          <span>Status</span>
          <select className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-xs text-foreground" value={statusFilter} onChange={(event) => setStatusFilter(event.target.value)}>
            <option value="all">All statuses</option>
            {statusOptions.map((status) => <option key={status} value={status}>{status}</option>)}
          </select>
        </label>
        <label className="space-y-1 text-[11px] text-muted-foreground">
          <span>Label</span>
          <select className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-xs text-foreground" value={labelFilter} onChange={(event) => setLabelFilter(event.target.value)}>
            <option value="all">All labels</option>
            {labelOptions.map((label) => <option key={label} value={label}>{label}</option>)}
          </select>
        </label>
        <label className="space-y-1 text-[11px] text-muted-foreground">
          <span>Priority</span>
          <select className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-xs text-foreground" value={priorityFilter} onChange={(event) => setPriorityFilter(event.target.value)}>
            <option value="all">All priorities</option>
            {priorityOptions.map((priority) => <option key={priority} value={priority}>P{priority}</option>)}
          </select>
        </label>
        <label className="space-y-1 text-[11px] text-muted-foreground">
          <span>Relation</span>
          <select className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-xs text-foreground" value={relationFilter} onChange={(event) => setRelationFilter(event.target.value)}>
            <option value="all">All relations</option>
            {relationOptions.map((relation) => <option key={relation} value={relation}>{relation}</option>)}
          </select>
        </label>
        <label className="space-y-1 text-[11px] text-muted-foreground">
          <span>Cluster</span>
          <select className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-xs text-foreground" value={clusterBy} onChange={(event) => {
            const value = event.target.value;
            if (value === "topology" || value === "status" || value === "label") setClusterBy(value);
          }}>
            <option value="topology">Topology</option>
            <option value="status">Status</option>
            <option value="label">Label</option>
          </select>
        </label>
        <label className="space-y-1 text-[11px] text-muted-foreground">
          <span>Size by</span>
          <select className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-xs text-foreground" value={sizeMetric} onChange={(event) => { if (isSizeMetric(event.target.value)) setSizeMetric(event.target.value); }}>
            {BV_SIZE_METRICS.map(([key, label]) => <option key={key} value={key}>{label}</option>)}
          </select>
        </label>
        <label className="mt-4 flex h-9 min-w-32 items-center gap-2 rounded-md border border-admin-border bg-background px-2 text-xs text-muted-foreground xl:mt-auto">
          <input type="checkbox" className="size-3.5 accent-foreground" checked={showRelationshipLabels} onChange={(event) => setShowRelationshipLabels(event.target.checked)} />
          Edge labels
        </label>
      </div>

      <div className="grid gap-2 border-b border-admin-border px-3 py-2.5 sm:grid-cols-2 xl:grid-cols-4">
        {intelligenceItems.map(([label, value, help]) => (
          <div key={label} className="rounded-md border border-admin-border bg-background px-2.5 py-2">
            <div className="flex min-w-0 items-center justify-between gap-2">
              <span className="truncate text-[11px] uppercase tracking-wide text-muted-foreground">{label}</span>
              <span className="max-w-[9rem] truncate font-mono text-xs text-foreground">{value}</span>
            </div>
            <p className="mt-1 line-clamp-2 text-[11px] leading-snug text-muted-foreground">{help}</p>
          </div>
        ))}
      </div>

      {loading && nodes.length === 0 ? (
        <div className="space-y-3 p-3">
          <div className="flex items-center gap-2 text-sm text-muted-foreground">
            <Loader2 className="size-4 animate-spin" />
            Loading graph projection
          </div>
          <Skeleton className="h-[420px] w-full rounded-lg" />
        </div>
      ) : nodes.length === 0 ? (
        <p className="m-3 rounded-md border border-admin-border bg-background p-4 text-sm text-muted-foreground">
          No graph projection returned yet.
        </p>
      ) : (
        <div className="grid lg:grid-cols-[minmax(0,1fr)_20rem]">
          <div className="border-b border-admin-border bg-background lg:border-b-0 lg:border-r">
            <BeadsFlowGraph
              nodes={nodes}
              edges={edges}
              selectedNodeId={selectedNode?.id}
              prerequisiteIds={dependencyExplanation?.upstream}
              dependentIds={dependencyExplanation?.downstream}
              showRelationshipLabels={showRelationshipLabels}
              sizeMetric={sizeMetric}
              onSelectNode={setSelectedNodeId}
            />
          </div>
          <aside className="min-w-0 overflow-hidden p-3">
            <h3 className="text-sm font-medium text-foreground">Bead detail</h3>
            {truncationNotice && <p className="mt-2 text-xs text-amber-400">{truncationNotice}</p>}
            <p className="mt-2 text-[11px] text-muted-foreground">Camera: {nodes.length} of {graphNodes.length} returned tasks. Orange: unresolved prerequisites. Blue: downstream work.</p>
            {selectedNode && projection && <div className="mt-3"><BeadBlockerExplanation nodes={graphNodes} edges={graphEdges} selectedId={selectedNode.id} source={projection.source} onSelect={setSelectedNodeId} /></div>}
            {selectedNode ? (
              <div className="mt-3 space-y-3">
                <div>
                  <p className="font-mono text-xs text-foreground">{selectedNode.id}</p>
                  <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{selectedNode.label || "No label returned by BV."}</p>
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {attrString(selectedNode, "status") ? <MiniTag>{attrString(selectedNode, "status")}</MiniTag> : null}
                  {attrString(selectedNode, "priority") ? <MiniTag className="border-amber-500/30 text-amber-300">P{attrString(selectedNode, "priority")}</MiniTag> : null}
                  {nodeLabels(selectedNode).slice(0, 5).map((label) => <MiniTag key={label}>{label}</MiniTag>)}
                </div>
                <div className="rounded-md border border-admin-border bg-background p-2">
                  <p className="text-[11px] text-muted-foreground">Connections</p>
                  <div className="mt-2 space-y-1.5">
                    {selectedEdges.length === 0 ? (
                      <p className="text-xs text-muted-foreground">No visible edges in the current filter.</p>
                    ) : selectedEdges.slice(0, 6).map((edge, index) => (
                      <p key={`${edge.from}-${edge.to}-${index}`} className="truncate font-mono text-[11px] text-muted-foreground">
                        {edge.from === selectedNode.id ? "out" : "in"} {edge.relation} {edge.from === selectedNode.id ? edge.to : edge.from}
                      </p>
                    ))}
                  </div>
                </div>
                <div className="rounded-md border border-admin-border bg-background p-2">
                  <p className="text-[11px] text-muted-foreground">BV graph metrics</p>
                  <div className="mt-2 grid gap-1.5">
                    {BV_DETAIL_METRICS.map(([key, label, help]) => (
                      <div key={key} className="grid grid-cols-[6.75rem_minmax(0,1fr)] gap-2 text-[11px]">
                        <span className="truncate text-foreground">{label}</span>
                        <span className="min-w-0 truncate font-mono text-muted-foreground" title={help}>{metricDisplay(selectedNode.attributes?.[key])}</span>
                      </div>
                    ))}
                  </div>
                </div>
                <div className="grid gap-1.5 text-[11px] text-muted-foreground">
                  {Object.entries(selectedNode.attributes ?? {})
                    .filter(([key]) => !BV_DETAIL_METRICS.some(([metricKey]) => metricKey === key))
                    .slice(0, 6)
                    .map(([key, value]) => (
                      <div key={key} className="grid grid-cols-[7.75rem_minmax(0,1fr)] gap-2">
                        <span className="truncate text-foreground">{key}</span>
                        <span className="min-w-0 truncate">{String(value)}</span>
                      </div>
                    ))}
                </div>
              </div>
            ) : (
              <p className="mt-3 text-sm text-muted-foreground">Select or hover a bead to inspect its BV attributes and graph edges.</p>
            )}
            <div className="mt-4 rounded-md border border-admin-border bg-background p-2">
              <p className="text-[11px] font-medium text-foreground">Visual grammar</p>
              <div className="mt-2 grid gap-1.5 text-[11px] text-muted-foreground">
                {[
                  ["Open", "#10b981"],
                  ["In progress", "#38bdf8"],
                  ["Blocked", "#f59e0b"],
                  ["Done", "#94a3b8"],
                ].map(([label, color]) => (
                  <div key={label} className="flex items-center gap-2">
                    <span className="size-2.5 rounded-full" style={{ backgroundColor: color }} />
                    <span>{label}</span>
                  </div>
                ))}
                <div className="mt-1 border-t border-admin-border pt-1.5">
                  <p>Node size follows the selected BV metric.</p>
                  <p>Ring color marks role: bridge, hub, authority, keystone, cycle, or status.</p>
                  <p>Edge color follows relationship type; dashed rings mark cycle members.</p>
                </div>
              </div>
            </div>
          </aside>
          <div className="grid gap-2 p-3 text-xs text-muted-foreground md:grid-cols-4">
            <div><span className="text-foreground">{sourceLabel}</span></div>
            <div>displayed {nodes.length} / {edges.length}</div>
            <div>orphans {stats?.orphan_node_count ?? 0}</div>
            <div className="truncate">{relationSummary || "no typed edges"}</div>
          </div>
        </div>
      )}
    </section>
  );
}

function CommandMatrix({ snapshot }: { snapshot: BeadsViewerSnapshot | null }) {
  const specs = snapshot?.command_specs ?? [];
  return (
    <section className="rounded-lg border border-admin-border bg-card p-3">
      <div className="mb-3 flex items-center gap-2">
        <h2 className="text-sm font-medium text-foreground">Upstream bv command coverage</h2>
        <MiniTag className="ml-auto">{specs.length} feeds</MiniTag>
      </div>
      <div className="grid gap-2 md:grid-cols-2 xl:grid-cols-3">
        {specs.map((spec) => (
          <div key={spec.key} className="rounded-md border border-admin-border bg-background p-2.5">
            <div className="flex items-center gap-2">
              <CommandBadge command={command(snapshot, spec.key)} />
              <p className="min-w-0 truncate text-sm text-foreground">{spec.label}</p>
              <MiniTag className="ml-auto uppercase">{spec.area}</MiniTag>
            </div>
            <p className="mt-2 truncate font-mono text-[10px] text-muted-foreground">{spec.command}</p>
          </div>
        ))}
      </div>
    </section>
  );
}

function ExportPack({ stats }: { stats?: BeadsGraphStats }) {
  const links = [
    ["JSON", "/api/beads-viewer?mode=full"],
    ["Stats", "/api/beads-viewer?format=stats"],
    ["DOT", "/api/beads-viewer?format=dot"],
    ["CSV", "/api/beads-viewer?format=csv"],
    ["Mermaid", "/api/beads-viewer?format=mermaid"],
    ["Neo4j JSON", "/api/beads-viewer?format=neo4j"],
    ["D3 CDN HTML", "/api/beads-viewer?format=d3-html"],
    ["BV SVG", "/api/beads-viewer?format=svg&graph_preset=compact"],
    ["BV HTML", "/api/beads-viewer?format=html&graph_preset=compact"],
  ] as const;

  return (
    <section className="rounded-lg border border-admin-border bg-card p-3">
      <div className="mb-3 flex flex-wrap items-center gap-2">
        <h2 className="text-sm font-medium text-foreground">Graph export pack</h2>
        <MiniTag className="ml-auto">D3 / Neo4j / SVG / DOT / CSV / Mermaid</MiniTag>
      </div>
      <div className="grid gap-2 md:grid-cols-3">
        <div className="rounded-md border border-admin-border bg-background p-3">
          <p className="text-xs text-muted-foreground">Orphans</p>
          <p className="mt-2 font-mono text-xl text-foreground">{stats?.orphan_node_count ?? 0}</p>
        </div>
        <div className="rounded-md border border-admin-border bg-background p-3">
          <p className="text-xs text-muted-foreground">Formats</p>
          <p className="mt-2 text-sm text-foreground">
            {(stats?.export_formats ?? ["json", "stats", "dot", "csv", "mermaid", "svg", "html"]).join(", ")}
          </p>
        </div>
        <div className="rounded-md border border-admin-border bg-background p-3">
          <p className="text-xs text-muted-foreground">Top relations</p>
          <p className="mt-2 text-sm text-foreground">
            {Object.entries(stats?.relation_counts ?? {})
              .sort((a, b) => b[1] - a[1])
              .slice(0, 3)
              .map(([name, count]) => `${name} ${count}`)
              .join(" / ") || "No edges detected"}
          </p>
        </div>
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        {links.map(([label, href]) => (
          <Button key={label} type="button" variant="outline" size="sm" asChild>
            <a href={href} target="_blank" rel="noreferrer">
              <ExternalLink className="size-3.5" />
              {label}
            </a>
          </Button>
        ))}
      </div>
    </section>
  );
}

function DistributionBars({ title, rows, empty }: { title: string; rows: Array<{ label: string; count: number }>; empty: string }) {
  const max = Math.max(1, ...rows.map((row) => row.count));
  return (
    <section className="rounded-lg border border-admin-border bg-card p-3">
      <h2 className="text-sm font-medium text-foreground">{title}</h2>
      <div className="mt-3 space-y-2">
        {rows.length === 0 ? (
          <p className="text-sm text-muted-foreground">{empty}</p>
        ) : rows.map((row) => (
          <div key={row.label} className="grid grid-cols-[7rem_minmax(0,1fr)_2rem] items-center gap-2 text-xs">
            <span className="truncate text-muted-foreground">{row.label}</span>
            <span className="h-1.5 overflow-hidden rounded-full bg-muted">
              <span className="block h-full rounded-full bg-foreground" style={{ width: `${Math.max(8, (row.count / max) * 100)}%` }} />
            </span>
            <span className="text-right font-mono text-foreground">{row.count}</span>
          </div>
        ))}
      </div>
    </section>
  );
}

function AnalyticsPanel({ analytics }: { analytics: AnalyticsBucket }) {
  return (
    <section className="grid gap-4 xl:grid-cols-3">
      <DistributionBars title="Label load" rows={analytics.labelLoad.map((row) => ({ label: row.label, count: row.count }))} empty="No labels returned by BV yet." />
      <DistributionBars title="Priority spread" rows={analytics.prioritySpread.map((row) => ({ label: row.priority, count: row.count }))} empty="No priority values returned yet." />
      <section className="rounded-lg border border-admin-border bg-card p-3">
        <h2 className="text-sm font-medium text-foreground">Blockers</h2>
        <p className="mt-3 font-mono text-3xl text-foreground">{analytics.blockerCount}</p>
        <p className="mt-2 text-xs leading-relaxed text-muted-foreground">
          Counted from status, type, and title fields across the loaded Beads rows.
        </p>
      </section>
    </section>
  );
}

function TimelinePanel({ events, command: result }: { events: HistoryEvent[]; command?: JsonCommandResult }) {
  return (
    <section className="rounded-lg border border-admin-border bg-card">
      <div className="flex items-center gap-2 border-b border-admin-border px-3 py-2.5">
        <h2 className="text-sm font-medium text-foreground">BV history timeline</h2>
        <CommandBadge command={result} />
        {result ? <span className="ml-auto text-[10px] text-muted-foreground">{result.command}</span> : null}
      </div>
      <div className="divide-y divide-admin-border">
        {events.length === 0 ? (
          <p className="px-3 py-4 text-sm text-muted-foreground">No events returned by bv -robot-history yet.</p>
        ) : events.map((event) => (
          <article key={`${event.id}-${event.title}`} className="grid gap-2 px-3 py-3 md:grid-cols-[9rem_minmax(0,1fr)]">
            <div className="font-mono text-[11px] text-muted-foreground">
              <p>{event.at ?? "time n/a"}</p>
              {event.kind ? <p className="mt-1">{event.kind}</p> : null}
            </div>
            <div className="min-w-0">
              <p className="truncate text-sm font-medium text-foreground">{event.title}</p>
              <div className="mt-2 flex flex-wrap gap-1.5">
                <MiniTag>{event.id.slice(0, 12)}</MiniTag>
                {event.bead ? <MiniTag>{event.bead}</MiniTag> : null}
                {event.author ? <MiniTag>{event.author}</MiniTag> : null}
              </div>
            </div>
          </article>
        ))}
      </div>
    </section>
  );
}

function EpicProgressPanel({ epics }: { epics: EpicProgress[] }) {
  return (
    <section className="rounded-lg border border-admin-border bg-card p-3">
      <div className="mb-3 flex items-center gap-2">
        <h2 className="text-sm font-medium text-foreground">Epic / parent progress</h2>
        <MiniTag className="ml-auto">BV parent fields</MiniTag>
      </div>
      <div className="space-y-3">
        {epics.length === 0 ? (
          <p className="text-sm text-muted-foreground">No epic, parent, or track fields returned in the loaded Beads data.</p>
        ) : epics.map((epic) => {
          const doneWidth = epic.total === 0 ? 0 : (epic.done / epic.total) * 100;
          const blockedWidth = epic.total === 0 ? 0 : (epic.blocked / epic.total) * 100;
          return (
            <div key={epic.id}>
              <div className="flex items-center gap-2 text-xs">
                <span className="min-w-0 flex-1 truncate text-foreground">{epic.id}</span>
                <span className="font-mono text-muted-foreground">{epic.done}/{epic.total}</span>
              </div>
              <div className="mt-1 flex h-2 overflow-hidden rounded-full bg-muted">
                <span className="bg-emerald-500/70" style={{ width: `${doneWidth}%` }} />
                <span className="bg-amber-500/70" style={{ width: `${blockedWidth}%` }} />
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}

function ParityPanel({ readyCommandCount, commandCount }: { readyCommandCount: number; commandCount: number }) {
  return (
    <section className="rounded-lg border border-admin-border bg-card p-3">
      <div className="mb-3 flex items-center gap-2">
        <h2 className="text-sm font-medium text-foreground">beads_viewer parity</h2>
        <MiniTag className="ml-auto">{readyCommandCount}/{commandCount}</MiniTag>
      </div>
      <div className="grid gap-2">
        {BV_PARITY.map(([label, description]) => (
          <div key={label} className="rounded-md border border-admin-border bg-background p-2.5">
            <p className="text-sm text-foreground">{label}</p>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{description}</p>
          </div>
        ))}
      </div>
    </section>
  );
}

function RuntimeCompatibilityPanel({ runtime }: { runtime?: BeadsRuntimeCompatibility }) {
  const missing = runtime?.missing_upstream_commands ?? [];
  const available = runtime?.available_upstream_commands ?? [];
  const statusText = runtime?.upgrade_recommended ? "upgrade recommended" : "current";

  return (
    <section className="rounded-lg border border-admin-border bg-card p-3">
      <div className="mb-3 flex flex-wrap items-center gap-2">
        <div>
          <h2 className="text-sm font-medium text-foreground">br runtime compatibility</h2>
          <p className="mt-1 text-xs text-muted-foreground">
            Compared with upstream beads_rust {runtime?.reference_version ?? "0.2.16"} robot features.
          </p>
        </div>
        <MiniTag className={cn("ml-auto", runtime?.upgrade_recommended ? "border-amber-500/30 text-amber-300" : "border-emerald-500/30 text-emerald-300")}>
          {statusText}
        </MiniTag>
      </div>
      <div className="grid gap-2 md:grid-cols-3">
        <div className="rounded-md border border-admin-border bg-background p-2.5">
          <p className="text-[11px] text-muted-foreground">Installed</p>
          <p className="mt-1 font-mono text-sm text-foreground">{runtime?.installed_version ?? runtime?.raw_version ?? "unknown"}</p>
        </div>
        <div className="rounded-md border border-admin-border bg-background p-2.5">
          <p className="text-[11px] text-muted-foreground">Available upstream commands</p>
          <p className="mt-1 text-xs text-foreground">{available.length ? available.join(", ") : "none detected yet"}</p>
        </div>
        <div className="rounded-md border border-admin-border bg-background p-2.5">
          <p className="text-[11px] text-muted-foreground">Missing upstream commands</p>
          <p className="mt-1 text-xs text-foreground">{missing.length ? missing.join(", ") : "none"}</p>
        </div>
      </div>
      <div className="mt-3 space-y-1.5">
        {(runtime?.notes ?? ["Runtime probe has not loaded yet."]).map((note) => (
          <p key={note} className="text-xs leading-relaxed text-muted-foreground">{note}</p>
        ))}
      </div>
    </section>
  );
}

function BeadsActionPanel({
  rows,
  busy,
  result,
  onRun,
}: {
  rows: BeadRow[];
  busy: boolean;
  result: BeadsActionResult | null;
  onRun: (payload: JsonObject) => Promise<void>;
}) {
  const firstId = rows.find((row) => row.id)?.id ?? "";
  const [selectedId, setSelectedId] = useState(firstId);
  const [createTitle, setCreateTitle] = useState("");
  const [createDescription, setCreateDescription] = useState("");
  const [createPriority, setCreatePriority] = useState("2");
  const [createLabels, setCreateLabels] = useState("company-os");
  const [editStatus, setEditStatus] = useState("in_progress");
  const [editPriority, setEditPriority] = useState("1");
  const [editLabels, setEditLabels] = useState("");
  const [dependsOn, setDependsOn] = useState("");
  const [depType, setDepType] = useState("blocks");
  const [comment, setComment] = useState("");
  const [deferUntil, setDeferUntil] = useState("tomorrow");
  const [reason, setReason] = useState("");
  const [gateName, setGateName] = useState("ci_green");
  const [gateProvider, setGateProvider] = useState("company-os");
  const [gateStatus, setGateStatus] = useState("pass");
  const [gateNote, setGateNote] = useState("");

  useEffect(() => {
    if (!selectedId && firstId) setSelectedId(firstId);
  }, [firstId, selectedId]);

  const submitCreate = (event: FormEvent) => {
    event.preventDefault();
    void onRun({
      action: "create",
      title: createTitle,
      description: createDescription,
      priority: createPriority,
      labels: createLabels,
      issue_type: "task",
    });
  };

  const submitEdit = (event: FormEvent) => {
    event.preventDefault();
    void onRun({
      action: "update",
      id: selectedId,
      status: editStatus,
      priority: editPriority,
      labels: editLabels,
    });
  };

  const submitDependency = (event: FormEvent) => {
    event.preventDefault();
    void onRun({ action: "add_dependency", id: selectedId, depends_on: dependsOn, dep_type: depType });
  };

  const submitComment = (event: FormEvent) => {
    event.preventDefault();
    void onRun({ action: "add_comment", id: selectedId, comment });
  };

  const submitDefer = (event: FormEvent) => {
    event.preventDefault();
    void onRun({ action: "defer", id: selectedId, until: deferUntil });
  };

  const submitGate = (event: FormEvent) => {
    event.preventDefault();
    void onRun({
      action: "gate_report",
      id: selectedId,
      gate: gateName,
      provider: gateProvider,
      status: gateStatus,
      note: gateNote,
    });
  };

  const actionReceipt = result?.result;

  return (
    <section className="rounded-lg border border-admin-border bg-card" data-testid="beads-action-panel">
      <div className="flex flex-wrap items-center gap-2 border-b border-admin-border px-3 py-2.5">
        <div>
          <h2 className="text-sm font-medium text-foreground">Beads actions</h2>
          <p className="text-xs text-muted-foreground">Manage ledger work without leaving Workspace.</p>
        </div>
        {busy ? <MiniTag className="ml-auto"><Loader2 className="mr-1 size-3 animate-spin" /> running</MiniTag> : null}
      </div>

      <div className="grid gap-3 p-3 xl:grid-cols-[minmax(0,1.05fr)_minmax(0,1fr)_minmax(0,1fr)]">
        <form className="space-y-2 rounded-md border border-admin-border bg-background p-3" onSubmit={submitCreate}>
          <h3 className="text-xs font-medium text-foreground">Create bead</h3>
          <input className="h-9 w-full rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" placeholder="Title" value={createTitle} onChange={(event) => setCreateTitle(event.target.value)} />
          <textarea className="min-h-20 w-full rounded-md border border-admin-border bg-card px-2 py-2 text-xs text-foreground" placeholder="Description" value={createDescription} onChange={(event) => setCreateDescription(event.target.value)} />
          <div className="grid grid-cols-[5rem_minmax(0,1fr)] gap-2">
            <select className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" value={createPriority} onChange={(event) => setCreatePriority(event.target.value)}>
              {[0, 1, 2, 3, 4].map((priority) => <option key={priority} value={priority}>P{priority}</option>)}
            </select>
            <input className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" placeholder="labels, comma-separated" value={createLabels} onChange={(event) => setCreateLabels(event.target.value)} />
          </div>
          <Button type="submit" size="sm" disabled={busy || !createTitle.trim()} className="w-full">Create</Button>
        </form>

        <div className="space-y-2 rounded-md border border-admin-border bg-background p-3">
          <h3 className="text-xs font-medium text-foreground">Selected bead</h3>
          <select className="h-9 w-full rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" value={selectedId} onChange={(event) => setSelectedId(event.target.value)}>
            <option value="">Choose bead</option>
            {rows.filter((row) => row.id).map((row) => <option key={row.id} value={row.id}>{row.id} · {row.title}</option>)}
          </select>
          <div className="grid grid-cols-2 gap-2 md:grid-cols-4">
            <Button type="button" variant="outline" size="sm" disabled={busy || !selectedId} onClick={() => void onRun({ action: "claim", id: selectedId })}>Claim/start</Button>
            <Button type="button" variant="outline" size="sm" disabled={busy || !selectedId} onClick={() => void onRun({ action: "close", id: selectedId, reason })}>Close</Button>
            <Button type="button" variant="outline" size="sm" disabled={busy || !selectedId} onClick={() => void onRun({ action: "reopen", id: selectedId, reason })}>Reopen</Button>
            <Button type="button" variant="outline" size="sm" disabled={busy || !selectedId} onClick={() => void onRun({ action: "undefer", id: selectedId })}>Undefer</Button>
          </div>
          <input className="h-9 w-full rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" placeholder="Reason for close/reopen" value={reason} onChange={(event) => setReason(event.target.value)} />
          <form className="grid gap-2" onSubmit={submitEdit}>
            <div className="grid grid-cols-3 gap-2">
              <select className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" value={editStatus} onChange={(event) => setEditStatus(event.target.value)}>
                {["open", "in_progress", "blocked", "deferred", "closed"].map((status) => <option key={status} value={status}>{status}</option>)}
              </select>
              <select className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" value={editPriority} onChange={(event) => setEditPriority(event.target.value)}>
                {[0, 1, 2, 3, 4].map((priority) => <option key={priority} value={priority}>P{priority}</option>)}
              </select>
              <Button type="submit" size="sm" disabled={busy || !selectedId}>Apply</Button>
            </div>
            <input className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" placeholder="replace labels, comma-separated" value={editLabels} onChange={(event) => setEditLabels(event.target.value)} />
          </form>
        </div>

        <div className="space-y-2 rounded-md border border-admin-border bg-background p-3">
          <h3 className="text-xs font-medium text-foreground">Relations and maintenance</h3>
          <form className="grid grid-cols-[minmax(0,1fr)_6.25rem] gap-2" onSubmit={submitDependency}>
            <input className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" placeholder="depends on bead id" value={dependsOn} onChange={(event) => setDependsOn(event.target.value)} />
            <select className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" value={depType} onChange={(event) => setDepType(event.target.value)}>
              {["blocks", "related", "parent-child"].map((type) => <option key={type} value={type}>{type}</option>)}
            </select>
            <Button type="submit" variant="outline" size="sm" disabled={busy || !selectedId || !dependsOn.trim()} className="col-span-2">Add dependency</Button>
          </form>
          <form className="grid gap-2" onSubmit={submitComment}>
            <textarea className="min-h-16 rounded-md border border-admin-border bg-card px-2 py-2 text-xs text-foreground" placeholder="Comment" value={comment} onChange={(event) => setComment(event.target.value)} />
            <Button type="submit" variant="outline" size="sm" disabled={busy || !selectedId || !comment.trim()}>Add comment</Button>
          </form>
          <form className="grid grid-cols-[minmax(0,1fr)_7rem] gap-2" onSubmit={submitDefer}>
            <input className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" placeholder="tomorrow, +1h, 2026-07-05" value={deferUntil} onChange={(event) => setDeferUntil(event.target.value)} />
            <Button type="submit" variant="outline" size="sm" disabled={busy || !selectedId || !deferUntil.trim()}>Defer</Button>
          </form>
          <form className="grid gap-2" onSubmit={submitGate}>
            <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_5rem] gap-2">
              <input className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" placeholder="gate name" value={gateName} onChange={(event) => setGateName(event.target.value)} />
              <input className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" placeholder="provider" value={gateProvider} onChange={(event) => setGateProvider(event.target.value)} />
              <select className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" value={gateStatus} onChange={(event) => setGateStatus(event.target.value)}>
                {["pass", "fail"].map((status) => <option key={status} value={status}>{status}</option>)}
              </select>
            </div>
            <input className="h-9 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground" placeholder="gate note" value={gateNote} onChange={(event) => setGateNote(event.target.value)} />
            <div className="grid grid-cols-2 gap-2">
              <Button type="submit" variant="outline" size="sm" disabled={busy || !selectedId || !gateName.trim()}>Report gate</Button>
              <Button type="button" variant="outline" size="sm" disabled={busy || !selectedId} onClick={() => void onRun({ action: "gate_list", id: selectedId })}>List gates</Button>
            </div>
          </form>
          <div className="grid grid-cols-3 gap-2">
            <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => void onRun({ action: "doctor" })}>Doctor</Button>
            <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => void onRun({ action: "sync_status" })}>Sync</Button>
            <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => void onRun({ action: "sync_flush" })}>Flush</Button>
          </div>
        </div>
      </div>

      {result ? (
        <div className="border-t border-admin-border p-3">
          <div className="flex flex-wrap items-center gap-2">
            <CommandBadge command={actionReceipt} />
            <span className="font-mono text-[11px] text-muted-foreground">{actionReceipt?.command ?? result.error ?? "action result"}</span>
          </div>
          <pre className="mt-2 max-h-48 overflow-auto rounded-md border border-admin-border bg-background p-3 text-[11px] leading-relaxed text-muted-foreground">
            {JSON.stringify(result, null, 2)}
          </pre>
        </div>
      ) : null}

      {selectedId ? <BeadCorrelationPanel beadId={selectedId} /> : null}
    </section>
  );
}

export default function WorkspaceBeadsPage() {
  const [snapshot, setSnapshot] = useState<BeadsViewerSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [graphLoading, setGraphLoading] = useState(false);
  const [loadedModes, setLoadedModes] = useState<Set<string>>(() => new Set());
  const [error, setError] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<TabId>("overview");
  const [actionBusy, setActionBusy] = useState(false);
  const [actionResult, setActionResult] = useState<BeadsActionResult | null>(null);

  const loadMode = useCallback(async (mode: string, options: { background?: boolean } = {}) => {
    if (!options.background) setLoading(true);
    if (mode === "graph") setGraphLoading(true);
    if (!options.background) setError(null);
    try {
      const res = await fetch(`/api/beads-viewer?mode=${encodeURIComponent(mode)}`, { cache: "no-store" });
      if (!res.ok) throw new Error(`beads viewer ${res.status}`);
      // SAFETY: the Beads Viewer GET route owns this snapshot envelope and mergeSnapshots reads only its declared fields.
      const next = (await res.json()) as BeadsViewerSnapshot;
      setSnapshot((prev) => mergeSnapshots(prev, next));
      setLoadedModes((prev) => new Set(prev).add(mode));
    } catch (err) {
      if (!options.background) setError(err instanceof Error ? err.message : "Failed to load Beads Viewer snapshot");
    } finally {
      if (!options.background) setLoading(false);
      if (mode === "graph") setGraphLoading(false);
    }
  }, []);

  const load = useCallback(async () => {
    setLoadedModes(new Set());
    setSnapshot(null);
    await loadMode("fast");
    void loadMode("graph", { background: true });
  }, [loadMode]);

  const runBeadsAction = useCallback(async (payload: JsonObject) => {
    setActionBusy(true);
    setError(null);
    try {
      const res = await fetch("/api/beads-viewer", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(payload),
      });
      // SAFETY: the Beads Viewer action route owns this result envelope and the error path reads its declared fields.
      const next = (await res.json()) as BeadsActionResult;
      setActionResult(next);
      if (!res.ok) throw new Error(next.error ?? next.result?.error ?? `beads action ${res.status}`);
      await load();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to run Beads action");
    } finally {
      setActionBusy(false);
    }
  }, [load]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    const modeByTab = {
      planning: "planning",
      graph: "graph",
      labels: "labels",
      history: "history",
      forecast: "forecast",
      alerts: "planning",
      exports: "graph",
      raw: "full",
    } satisfies Partial<Record<TabId, string>>;
    const mode = readKnownValue(modeByTab, activeTab);
    if (!mode || loadedModes.has(mode)) return;
    void loadMode(mode, { background: true });
  }, [activeTab, loadedModes, loadMode]);

  const triage = asRecord(commandData(snapshot, "triage"))?.triage;
  const triageRecord = asRecord(triage);
  const quickRef = asRecord(triageRecord?.quick_ref);
  const projectHealth = asRecord(triageRecord?.project_health);
  const counts = asRecord(projectHealth?.counts);
  const graphStats = snapshot?.graph_export?.stats;
  const nextPick = withReputation(toBeadRow(commandData(snapshot, "next")), snapshot);
  const allCommands = snapshot ? Object.values(snapshot.commands ?? {}) : [];
  const readyCommandCount = allCommands.filter((item) => item.ok).length;

  const readyRows = useMemo(
    () => asArray(commandData(snapshot, "ready")).map(toBeadRow).map((row) => withReputation(row, snapshot)),
    [snapshot],
  );
  const topPicks = useMemo(
    () => asArray(quickRef?.top_picks).map(toBeadRow).map((row) => withReputation(row, snapshot)),
    [quickRef, snapshot],
  );
  const blockers = useMemo(
    () => asArray(triageRecord?.blockers_to_clear).map(toBeadRow).map((row) => withReputation(row, snapshot)),
    [triageRecord, snapshot],
  );
  const quickWins = useMemo(
    () => asArray(triageRecord?.quick_wins).map(toBeadRow).map((row) => withReputation(row, snapshot)),
    [triageRecord, snapshot],
  );
  const planningRows = useMemo(
    () => collectRows(commandData(snapshot, "plan")).concat(collectRows(commandData(snapshot, "priority")), collectRows(commandData(snapshot, "suggest"))).slice(0, 24),
    [snapshot],
  );
  const labelRows = useMemo(
    () => collectRows(commandData(snapshot, "triageByLabel")).concat(collectRows(commandData(snapshot, "labelHealth"))).slice(0, 24),
    [snapshot],
  );
  const historyRows = useMemo(
    () => collectRows(commandData(snapshot, "history")).concat(collectRows(commandData(snapshot, "orphans")), collectRows(commandData(snapshot, "fileHotspots"))).slice(0, 24),
    [snapshot],
  );
  const historyEvents = useMemo(() => collectHistoryEvents(commandData(snapshot, "history")), [snapshot]);
  const forecastRows = useMemo(
    () => collectRows(commandData(snapshot, "forecast")).concat(collectRows(commandData(snapshot, "capacity")), collectRows(commandData(snapshot, "sprints"))).slice(0, 24),
    [snapshot],
  );
  const alertRows = useMemo(() => collectRows(commandData(snapshot, "alerts")), [snapshot]);
  const analyticsRows = useMemo(
    () => readyRows.concat(topPicks, blockers, quickWins, planningRows, labelRows, forecastRows, alertRows),
    [readyRows, topPicks, blockers, quickWins, planningRows, labelRows, forecastRows, alertRows],
  );
  const actionRows = useMemo(() => {
    const rowsById = new Map<string, BeadRow>();
    for (const row of readyRows.concat(topPicks, blockers, quickWins, planningRows, alertRows)) {
      if (row.id && !rowsById.has(row.id)) rowsById.set(row.id, row);
    }
    return Array.from(rowsById.values()).slice(0, 80);
  }, [readyRows, topPicks, blockers, quickWins, planningRows, alertRows]);
  const analytics = useMemo(() => buildAnalytics(analyticsRows), [analyticsRows]);
  const epicProgress = useMemo(() => buildEpicProgress(analyticsRows, snapshot?.graph_export?.projection), [analyticsRows, snapshot?.graph_export?.projection]);

  return (
    <div className="space-y-3">
      <section className="border-b border-admin-border pb-3">
        <div className="flex flex-col gap-3 lg:flex-row lg:items-start lg:justify-between">
          <div className="max-w-2xl">
            <p className="font-mono text-[10px] uppercase tracking-[0.18em] text-muted-foreground">Beads Viewer / task ledger</p>
            <h1 className="mt-2 text-2xl font-semibold tracking-tight text-foreground">Company OS Beads</h1>
            <p className="mt-2 max-w-2xl text-sm leading-relaxed text-muted-foreground">
              Live `br` ledger rows and `bv` robot triage, organized as a production task ledger: ready work, graph
              camera, PageRank insight, Kanban-style flow, exports, and robot feeds.
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button type="button" variant="outline" size="sm" disabled={loading || graphLoading} onClick={() => void load()}>
              {loading || graphLoading ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}
              Refresh
            </Button>
            <Button type="button" variant="outline" size="sm" asChild>
              <a href="/api/beads-viewer?mode=full" target="_blank" rel="noreferrer">
                <ExternalLink className="size-3.5" />
                Robot JSON
              </a>
            </Button>
            <Button type="button" variant="outline" size="sm" asChild>
              <a href="/api/beads-viewer?format=html&graph_preset=compact" target="_blank" rel="noreferrer">
                <Network className="size-3.5" />
                BV graph
              </a>
            </Button>
          </div>
        </div>
      </section>

      {error ? (
        <div className="rounded-lg border border-red-500/30 bg-red-500/5 p-3 text-sm text-red-300">{error}</div>
      ) : null}

      {loading && !snapshot ? (
        <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-4">
          {Array.from({ length: 4 }).map((_, index) => (
            <Skeleton key={index} className="h-24 rounded-lg" />
          ))}
        </div>
      ) : (
        <>
          <SummaryStrip
            items={[
              { label: "Ready beads", value: String(quickRef?.actionable_count ?? readyRows.length), detail: "claimable" },
              { label: "Blocked", value: String(quickRef?.blocked_count ?? counts?.blocked ?? 0), detail: "needs unblock" },
              { label: "Graph nodes", value: String(graphStats?.node_count ?? 0), detail: "bv projection" },
              { label: "Graph edges", value: String(graphStats?.edge_count ?? 0), detail: "dependencies" },
              { label: "Relations", value: String(graphStats?.unique_relation_count ?? 0), detail: "typed edges" },
              { label: "Robot feeds", value: `${readyCommandCount}/${allCommands.length}`, detail: "loaded" },
            ]}
          />

          <BeadsActionPanel rows={actionRows} busy={actionBusy} result={actionResult} onRun={runBeadsAction} />

          <div className="grid min-w-0 grid-cols-2 gap-1 rounded-lg border border-admin-border bg-card p-1 sm:flex sm:flex-wrap" data-testid="beads-viewer-tabs">
            {TAB_DEFS.map((tab) => (
              <button
                key={tab.id}
                type="button"
                className={cn(
                  "flex min-w-0 items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs transition-colors sm:shrink-0",
                  activeTab === tab.id ? "bg-foreground text-background" : "text-muted-foreground hover:bg-muted/60 hover:text-foreground",
                )}
                onClick={() => setActiveTab(tab.id)}
              >
                {tab.icon}
                <span className="min-w-0 truncate">{tab.label}</span>
              </button>
            ))}
          </div>

          {activeTab === "overview" ? (
            <div className="space-y-4">
              <div className="grid gap-4 xl:grid-cols-[minmax(0,1fr)_22rem]">
                <GraphPreview projection={snapshot?.graph_export?.projection} stats={snapshot?.graph_export?.stats} loading={graphLoading} />
                <div className="space-y-4">
                  <section className="rounded-lg border border-admin-border bg-card p-3">
                    <div className="flex items-center gap-2">
                      <h2 className="text-sm font-medium text-foreground">Next bead</h2>
                      <CommandBadge command={command(snapshot, "next")} />
                    </div>
                    <div className="mt-3 flex flex-wrap items-center gap-2">
                      <span className="rounded-md border border-admin-border bg-background px-2 py-1 font-mono text-xs text-foreground">
                        {nextPick.id ?? "none"}
                      </span>
                      {nextPick.priority != null ? <MiniTag className="border-amber-500/30 text-amber-300">P{nextPick.priority}</MiniTag> : null}
                      <MiniTag>score {scoreLabel(nextPick.score)}</MiniTag>
                      {nextPick.reputation ? <MiniTag className={reputationTone(nextPick.reputation)}>{reputationLabel(nextPick.reputation)}</MiniTag> : null}
                    </div>
                    <h3 className="mt-3 text-base font-medium text-foreground">{nextPick.title ?? "No top pick returned"}</h3>
                    {nextPick.action ? <p className="mt-2 text-sm leading-relaxed text-muted-foreground">{nextPick.action}</p> : null}
                    <div className="mt-3 grid gap-1.5">
                      {(nextPick.reasons ?? []).slice(0, 5).map((reason) => (
                        <div key={reason} className="rounded-md border border-admin-border bg-background px-2.5 py-2 text-xs text-muted-foreground">
                          {reason}
                        </div>
                      ))}
                    </div>
                  </section>
                  <RuntimeCompatibilityPanel runtime={snapshot?.runtime} />
                  <ParityPanel readyCommandCount={readyCommandCount} commandCount={allCommands.length} />
                </div>
              </div>
              <div className="grid gap-4 xl:grid-cols-3">
                <BeadList title="Top picks" rows={topPicks.length ? topPicks : readyRows.slice(0, 8)} empty="No top picks returned." />
                <BeadList title="Quick wins" rows={quickWins} empty="No quick wins reported by bv." />
                <BeadList title="Blockers to clear" rows={blockers} empty="No blockers reported by bv." />
              </div>
              <CommandMatrix snapshot={snapshot} />
            </div>
          ) : null}

          {activeTab === "board" ? (
            <BeadsKanbanBoard rows={actionRows} busy={actionBusy} onRun={runBeadsAction} />
          ) : null}

          {activeTab === "ready" ? (
            <div className="grid gap-4 xl:grid-cols-2">
              <BeadList title="Ready ledger rows" rows={readyRows} empty="No ready work returned by br." />
              <JsonPanel title="Ledger ready" command={command(snapshot, "ready")} />
            </div>
          ) : null}

          {activeTab === "planning" ? (
            <div className="grid gap-4 xl:grid-cols-2">
              <BeadList title="Plan / priority / suggestions" rows={planningRows} empty="No planning data returned." />
              <JsonPanel title="Robot plan" command={command(snapshot, "plan")} />
              <JsonPanel title="Robot priority" command={command(snapshot, "priority")} />
              <JsonPanel title="Robot suggestions" command={command(snapshot, "suggest")} />
            </div>
          ) : null}

          {activeTab === "graph" ? (
            <div className="space-y-4">
              <GraphPreview projection={snapshot?.graph_export?.projection} stats={snapshot?.graph_export?.stats} loading={graphLoading} />
              <div className="grid gap-4 xl:grid-cols-2">
                <JsonPanel title="Robot graph" command={command(snapshot, "graph")} />
                <JsonPanel title="Graph insights" command={command(snapshot, "insights")} />
              </div>
            </div>
          ) : null}

          {activeTab === "labels" ? (
            <div className="space-y-4">
              <AnalyticsPanel analytics={analytics} />
              <div className="grid gap-4 xl:grid-cols-2">
                <BeadList title="Label attention" rows={labelRows} empty="No label data returned." />
                <JsonPanel title="Label health" command={command(snapshot, "labelHealth")} />
                <JsonPanel title="Label flow" command={command(snapshot, "labelFlow")} />
                <JsonPanel title="Triage by label" command={command(snapshot, "triageByLabel")} />
              </div>
            </div>
          ) : null}

          {activeTab === "history" ? (
            <div className="space-y-4">
              <TimelinePanel events={historyEvents} command={command(snapshot, "history")} />
              <div className="grid gap-4 xl:grid-cols-2">
                <BeadList title="History / orphans / file hotspots" rows={historyRows} empty="No history data returned." />
                <JsonPanel title="Git history" command={command(snapshot, "history")} />
                <JsonPanel title="Orphan commits" command={command(snapshot, "orphans")} />
                <JsonPanel title="File hotspots" command={command(snapshot, "fileHotspots")} />
              </div>
            </div>
          ) : null}

          {activeTab === "forecast" ? (
            <div className="space-y-4">
              <div className="grid gap-4 xl:grid-cols-2">
                <AnalyticsPanel analytics={analytics} />
                <EpicProgressPanel epics={epicProgress} />
              </div>
              <div className="grid gap-4 xl:grid-cols-2">
                <BeadList title="Forecast / capacity / sprints" rows={forecastRows} empty="No forecast data returned." />
                <JsonPanel title="Robot forecast" command={command(snapshot, "forecast")} />
                <JsonPanel title="Robot capacity" command={command(snapshot, "capacity")} />
                <JsonPanel title="Sprint list" command={command(snapshot, "sprints")} />
              </div>
            </div>
          ) : null}

          {activeTab === "alerts" ? (
            <div className="grid gap-4 xl:grid-cols-2">
              <BeadList title="Alerts" rows={alertRows} empty="No alerts returned." />
              <JsonPanel title="Robot alerts" command={command(snapshot, "alerts")} />
            </div>
          ) : null}

          {activeTab === "exports" ? <ExportPack stats={graphStats} /> : null}

          {activeTab === "raw" ? (
            <div className="grid gap-4 xl:grid-cols-2">
              {(snapshot?.command_specs ?? []).map((spec) => (
                <JsonPanel key={spec.key} title={spec.label} command={command(snapshot, spec.key)} />
              ))}
            </div>
          ) : null}
        </>
      )}
    </div>
  );
}
