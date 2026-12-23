// Agent work: who holds which task in the ledger, how long since it moved,
// what is ready, what is blocked, and what closed recently.
//
// The input is the `/api/beads-viewer?mode=agents` payload, which carries the
// JSON printed by four read-only ledger commands. Everything here is pure so
// the page and the tests share one reading of that data. Fields the ledger
// does not print are left undefined rather than guessed.

import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

export type HeldComment = { author: string; createdAt?: string; text: string };

/** How recently a held task was updated, judged by the ledger's own thresholds. */
export type Pace = "moving" | "quiet" | "stalled" | "unknown";

export type HeldTask = {
  id: string;
  title: string;
  status: string;
  priority?: number;
  issueType?: string;
  labels: string[];
  /** Tasks this one waits on. */
  dependsOn: number;
  /** Tasks waiting on this one. */
  blocks: number;
  /** Agent or person holding the task; null when nobody is assigned. */
  holder: string | null;
  updatedAt?: string;
  ageMinutes?: number;
  quietAfterMinutes?: number;
  stalledAfterMinutes?: number;
  pace: Pace;
  /** The ledger's own verdict and advice, shown as printed. */
  classification?: string;
  recommendedAction?: string;
  evidenceSources: string[];
  comments: HeldComment[];
};

export type ReadyTask = {
  id: string;
  title: string;
  priority?: number;
  issueType?: string;
  assignee: string | null;
  updatedAt?: string;
};

export type BlockedTask = {
  id: string;
  title: string;
  priority?: number;
  issueType?: string;
  blockedBy: string[];
  blockedByCount: number;
};

export type ClosedTask = {
  id: string;
  title: string;
  assignee: string | null;
  closedAt?: string;
  closeReason?: string;
};

export type WorkspaceCounts = {
  open?: number;
  ready?: number;
  blocked?: number;
  inProgress?: number;
  closed?: number;
};

export type AgentWorkSnapshot = {
  generatedAt?: string;
  counts: WorkspaceCounts;
  held: HeldTask[];
  ready: ReadyTask[];
  /** Total ready tasks when the ledger printed more than it listed. */
  readyTotal: number;
  blocked: BlockedTask[];
  blockedTotal: number;
  closed: ClosedTask[];
  /** One entry per ledger command that failed, so a partial page says why. */
  problems: Array<{ source: string; message: string }>;
};

export type HolderGroup = {
  holder: string | null;
  tasks: HeldTask[];
  stalled: number;
  quiet: number;
};

/** A field read from decoded ledger JSON: present with some JSON value, or absent. */
type Field = JsonValue | undefined;

type LedgerRows = { items: JsonObject[]; total: number };

function rec(value: Field): JsonObject | null {
  return isRecordValue(value) ? value : null;
}

function str(value: Field): string | undefined {
  return isStringValue(value) && value.length > 0 ? value : undefined;
}

function num(value: Field): number | undefined {
  return isNumberValue(value) && Number.isFinite(value) ? value : undefined;
}

function list(value: Field): JsonValue[] {
  return Array.isArray(value) ? value : [];
}

function strings(value: Field): string[] {
  return list(value).filter((item): item is string => isStringValue(item));
}

function records(value: Field): JsonObject[] {
  return list(value).filter((item): item is JsonObject => isRecordValue(item));
}

/** `br list`-style output is either a bare array or `{ issues, total }`. */
function rows(data: Field): LedgerRows {
  const wrapped = rec(data);
  const items = records(wrapped ? wrapped.issues : data);
  return { items, total: (wrapped && num(wrapped.total)) ?? items.length };
}

export function paceOf(ageMinutes?: number, quietAfter?: number, stalledAfter?: number): Pace {
  if (ageMinutes === undefined || quietAfter === undefined || stalledAfter === undefined)
    return "unknown";
  if (ageMinutes >= stalledAfter) return "stalled";
  if (ageMinutes >= quietAfter) return "quiet";
  return "moving";
}

function parseHeld(outer: JsonObject): HeldTask | null {
  const issue = rec(outer.issue);
  const assessment: JsonObject = rec(outer.assessment) ?? {};
  const id = str(issue?.id);
  if (!issue || !id) return null;
  const ageMinutes = num(assessment.updated_age_minutes);
  const quietAfterMinutes = num(assessment.stale_threshold_minutes);
  const stalledAfterMinutes = num(assessment.abandoned_threshold_minutes);
  return {
    id,
    title: str(issue.title) ?? id,
    status: str(issue.status) ?? "unknown",
    priority: num(issue.priority),
    issueType: str(issue.issue_type),
    labels: strings(issue.labels),
    dependsOn: num(issue.dependency_count) ?? 0,
    blocks: num(issue.dependent_count) ?? 0,
    holder: str(assessment.assignee) ?? null,
    updatedAt: str(assessment.updated_at),
    ageMinutes,
    quietAfterMinutes,
    stalledAfterMinutes,
    pace: paceOf(ageMinutes, quietAfterMinutes, stalledAfterMinutes),
    classification: str(assessment.classification),
    recommendedAction: str(assessment.recommended_action),
    evidenceSources: strings(assessment.evidence_sources),
    comments: records(issue.latest_comments)
      .map((comment) => ({
        author: str(comment.author) ?? "unknown",
        createdAt: str(comment.created_at),
        text: str(comment.text) ?? "",
      }))
      .filter((comment) => comment.text.length > 0),
  };
}

export function parseAgentWork(payload: JsonValue): AgentWorkSnapshot {
  const commands: JsonObject = rec(rec(payload)?.commands) ?? {};
  const problems: AgentWorkSnapshot["problems"] = [];

  const dataOf = (key: string, source: string): Field => {
    const command = rec(commands[key]);
    if (!command) {
      problems.push({ source, message: "The ledger did not return this section." });
      return undefined;
    }
    if (command.ok !== true) {
      problems.push({
        source,
        message: str(command.error) ?? str(command.stderr) ?? "The ledger command failed.",
      });
      return undefined;
    }
    return command.data;
  };

  const coordination = rec(dataOf("coordination", "Held work"));
  const workspace = rec(rec(coordination?.summary)?.workspace) ?? {};
  const ready = rows(dataOf("ready", "Ready work"));
  const blocked = rows(dataOf("blocked", "Blocked work"));
  const closed = rows(dataOf("recentlyClosed", "Recently closed"));

  return {
    generatedAt: str(coordination?.generated_at) ?? str(rec(payload)?.generated_at),
    counts: {
      open: num(workspace.open),
      ready: num(workspace.ready),
      blocked: num(workspace.blocked),
      inProgress: num(workspace.in_progress),
      closed: num(workspace.closed),
    },
    held: records(coordination?.claims)
      .map(parseHeld)
      .filter((task): task is HeldTask => task !== null),
    ready: ready.items.flatMap((item) => {
      const id = str(item.id);
      return id
        ? [
            {
              id,
              title: str(item.title) ?? id,
              priority: num(item.priority),
              issueType: str(item.issue_type),
              assignee: str(item.assignee) ?? null,
              updatedAt: str(item.updated_at),
            },
          ]
        : [];
    }),
    readyTotal: ready.total,
    blocked: blocked.items.flatMap((item) => {
      const id = str(item.id);
      const blockedBy = strings(item.blocked_by);
      return id
        ? [
            {
              id,
              title: str(item.title) ?? id,
              priority: num(item.priority),
              issueType: str(item.issue_type),
              blockedBy,
              blockedByCount: num(item.blocked_by_count) ?? blockedBy.length,
            },
          ]
        : [];
    }),
    blockedTotal: blocked.total,
    closed: closed.items.flatMap((item) => {
      const id = str(item.id);
      return id
        ? [
            {
              id,
              title: str(item.title) ?? id,
              assignee: str(item.assignee) ?? null,
              closedAt: str(item.closed_at) ?? str(item.updated_at),
              closeReason: str(item.close_reason),
            },
          ]
        : [];
    }),
    problems,
  };
}

const PACE_ORDER = { stalled: 0, quiet: 1, unknown: 2, moving: 3 } satisfies Record<Pace, number>;

/** One group per holder, busiest first, with unassigned work last. */
export function groupByHolder(held: HeldTask[]): HolderGroup[] {
  const groups = new Map<string | null, HeldTask[]>();
  for (const task of held) {
    const existing = groups.get(task.holder);
    if (existing) existing.push(task);
    else groups.set(task.holder, [task]);
  }
  return [...groups.entries()]
    .map(([holder, tasks]) => ({
      holder,
      tasks: [...tasks].sort(
        (a, b) =>
          PACE_ORDER[a.pace] - PACE_ORDER[b.pace] ||
          (a.priority ?? 99) - (b.priority ?? 99) ||
          a.id.localeCompare(b.id),
      ),
      stalled: tasks.filter((task) => task.pace === "stalled").length,
      quiet: tasks.filter((task) => task.pace === "quiet").length,
    }))
    .sort((a, b) => {
      if ((a.holder === null) !== (b.holder === null)) return a.holder === null ? 1 : -1;
      return b.tasks.length - a.tasks.length || (a.holder ?? "").localeCompare(b.holder ?? "");
    });
}

export type PaceFilter = Pace | "all";

/** Held tasks whose id, title, holder or labels contain every word of the query. */
export function filterHeld(held: HeldTask[], query: string, pace: PaceFilter): HeldTask[] {
  const words = query
    .toLowerCase()
    .split(/\s+/)
    .filter((word) => word.length > 0);
  return held.filter((task) => {
    if (pace !== "all" && task.pace !== pace) return false;
    const haystack = [task.id, task.title, task.holder ?? "unassigned", ...task.labels]
      .join(" ")
      .toLowerCase();
    return words.every((word) => haystack.includes(word));
  });
}

/** The same word match for the plain lists, over whatever text a row shows. */
export function matchesQuery(fields: Array<string | null | undefined>, query: string): boolean {
  const words = query
    .toLowerCase()
    .split(/\s+/)
    .filter((word) => word.length > 0);
  const haystack = fields
    .filter((field) => field !== null && field !== undefined)
    .join(" ")
    .toLowerCase();
  return words.every((word) => haystack.includes(word));
}

// The staleness ruler draws time since the last update on a log scale, so an
// hour and a quarter of a year both stay readable on one line.
export const RULER_MIN_MINUTES = 10;
export const RULER_MAX_MINUTES = 180 * 24 * 60;

/** Where an age sits on the ruler, from 0 (10 minutes or less) to 1 (180 days or more). */
export function rulerPosition(minutes: number): number {
  const clamped = Math.min(RULER_MAX_MINUTES, Math.max(RULER_MIN_MINUTES, minutes));
  const span = Math.log10(RULER_MAX_MINUTES) - Math.log10(RULER_MIN_MINUTES);
  return (Math.log10(clamped) - Math.log10(RULER_MIN_MINUTES)) / span;
}

export type RulerMark = { task: HeldTask; position: number; level: number };

/**
 * One mark per held task with a recorded age. Tasks that would overlap share a
 * column and stack upward, so nine tasks last touched the same week read as a
 * tall column instead of one mark.
 */
export function layoutRuler(held: HeldTask[], columns = 72): RulerMark[] {
  const heights = new Map<number, number>();
  return held
    .filter((task) => task.ageMinutes !== undefined)
    .sort((a, b) => (a.ageMinutes ?? 0) - (b.ageMinutes ?? 0) || a.id.localeCompare(b.id))
    .map((task) => {
      const column = Math.round(rulerPosition(task.ageMinutes ?? 0) * (columns - 1));
      const level = heights.get(column) ?? 0;
      heights.set(column, level + 1);
      return { task, position: column / (columns - 1), level };
    });
}

/** "just now", "12 min ago", "5 h ago", "3 d ago" for a recorded time. */
export function formatAgo(iso: string | undefined, nowMs: number): string {
  if (!iso) return "time not recorded";
  const then = Date.parse(iso);
  if (!Number.isFinite(then)) return iso;
  const minutes = (nowMs - then) / 60_000;
  if (minutes < 1) return "just now";
  return `${formatMinutes(minutes)} ago`;
}

/** "35 min", "5 h", "48 d" — a duration, with the unit a reader expects at that size. */
export function formatMinutes(minutes?: number): string {
  if (minutes === undefined) return "unknown";
  if (minutes < 60) return `${Math.max(0, Math.round(minutes))} min`;
  if (minutes < 60 * 48) return `${Math.round(minutes / 60)} h`;
  return `${Math.round(minutes / (60 * 24))} d`;
}
