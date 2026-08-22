/**
 * Time-proportional layout for run execution events and for the cross-run grid.
 *
 * Bead: hsm-airflow-primitives-nwy.4.
 *
 * The console previously rendered `run_execution_events` as fixed-height rows,
 * so a 40 ms step and a 40 s step were visually identical. Everything needed to
 * scale them already exists on the wire — `run_execution_events` carries `ts`
 * and `duration_ms` (migration 20260526120000__run_execution_events.sql) and
 * `agent_runs` carries `started_at`/`finished_at` — so this module is pure
 * layout arithmetic over data the API already returns. No new endpoint, no
 * migration, no runtime change.
 *
 * Two rules this module holds to, because both are ways a chart can lie:
 *
 * 1. An event without a measured `duration_ms` is an *instant*, not a span. It
 *    is never assigned a fabricated width — it renders as a zero-width marker
 *    the component draws differently. Only measured spans get bars.
 * 2. Every approximation is reported in `notes` and raises `degraded`, so the
 *    surface can tell the operator the axis is not literal rather than quietly
 *    drawing a plausible-looking picture.
 */

import { isNumberValue, isStringValue } from "@/app/lib/json-value";

// ── Shared primitives ────────────────────────────────────────────────────────

/** Floor so a short-but-real span stays visible and clickable at any zoom. */
export const MIN_SPAN_PERCENT = 0.35;

/** Bounded DOM: rows longer than this collapse into time buckets. */
export const DEFAULT_MAX_SPANS_PER_ROW = 120;

/** Target tick count; the ladder below picks the nearest nice step. */
const TARGET_TICKS = 6;

const DAY_MS = 86_400_000;

const TICK_LADDER_MS = [
  1, 2, 5, 10, 25, 50, 100, 250, 500,
  1_000, 2_000, 5_000, 10_000, 15_000, 30_000,
  60_000, 120_000, 300_000, 600_000, 900_000, 1_800_000,
  3_600_000, 7_200_000, 21_600_000, 43_200_000, DAY_MS,
  // The ladder used to stop at 24h. A run index covering several weeks — the
  // default view is a 50-run window, which reached 896h here — then fell
  // through to the 24h step, asked for ~37 ticks, and got cut off by the bound
  // in `buildTicks`. The axis rendered 19 overlapping labels across the left
  // half and left the right half unlabelled entirely.
  2 * DAY_MS, 3 * DAY_MS, 7 * DAY_MS, 14 * DAY_MS, 30 * DAY_MS, 90 * DAY_MS,
];

export type TimeWindow = { startMs: number; endMs: number };

/**
 * Parse a wire timestamp to epoch milliseconds.
 *
 * Accepts the ISO-8601 strings Postgres `TIMESTAMPTZ` serializes to, plus raw
 * epoch numbers. Returns null for anything unusable so callers can count the
 * event as dropped instead of laying it out at epoch zero.
 */
export function parseEpochMs<T>(input: T): number | null {
  if (isNumberValue(input)) {
    return Number.isFinite(input) ? input : null;
  }
  if (!isStringValue(input)) return null;
  const trimmed = input.trim();
  if (!trimmed) return null;
  const parsed = Date.parse(trimmed);
  return Number.isNaN(parsed) ? null : parsed;
}

/** Positive, finite duration in ms, or null. Zero counts as unmeasured. */
export function parseDurationMs<T>(input: T): number | null {
  const value = isStringValue(input) ? Number(input) : input;
  if (!isNumberValue(value) || !Number.isFinite(value)) return null;
  if (value <= 0) return null;
  return value;
}

export function formatDuration(ms: number | null): string {
  if (ms == null || !Number.isFinite(ms) || ms < 0) return "—";
  if (ms < 1) return "<1ms";
  if (ms < 1_000) return `${Math.round(ms)}ms`;
  if (ms < 60_000) {
    const seconds = ms / 1_000;
    return `${seconds < 10 ? seconds.toFixed(1) : Math.round(seconds)}s`;
  }
  if (ms < 3_600_000) {
    const minutes = Math.floor(ms / 60_000);
    const seconds = Math.round((ms % 60_000) / 1_000);
    return seconds === 0 ? `${minutes}m` : `${minutes}m ${String(seconds).padStart(2, "0")}s`;
  }
  const hours = Math.floor(ms / 3_600_000);
  const minutes = Math.round((ms % 3_600_000) / 60_000);
  return minutes === 0 ? `${hours}h` : `${hours}h ${String(minutes).padStart(2, "0")}m`;
}

/** Offset from the domain start, for axis labels. Never a wall-clock time. */
export function formatOffset(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0";
  // Axis labels only. `formatDuration` tops out at hours, which is right for a
  // run's own duration but unreadable as a scale marker on a multi-week window —
  // it produced "336h", "360h", "384h" where "14d", "15d", "16d" is legible at a
  // glance. Two days is the threshold so a one-day window still reads "24h".
  if (ms >= 2 * DAY_MS) {
    const days = ms / DAY_MS;
    const rounded = Math.round(days);
    return Math.abs(days - rounded) < 0.05 ? `${rounded}d` : `${days.toFixed(1)}d`;
  }
  return formatDuration(ms);
}

function niceStep(domainMs: number): number {
  const raw = domainMs / TARGET_TICKS;
  for (const step of TICK_LADDER_MS) {
    if (step >= raw) return step;
  }
  // Past the end of the ladder, round up to a whole number of days rather than
  // returning its largest entry. The old fallback made the step SMALLER than
  // the domain needed, so the tick count grew without bound and `buildTicks`
  // truncated the axis mid-window. This keeps ~TARGET_TICKS labels for any
  // domain, however long, so the ladder can never be outgrown again.
  return Math.max(DAY_MS, Math.ceil(raw / DAY_MS) * DAY_MS);
}

function clampPercent(value: number): number {
  if (!Number.isFinite(value)) return 0;
  if (value < 0) return 0;
  if (value > 100) return 100;
  return value;
}

export type TimelineTick = {
  offsetPercent: number;
  atMs: number;
  label: string;
};

export function buildTicks(domainStartMs: number, domainMs: number): TimelineTick[] {
  if (!Number.isFinite(domainMs) || domainMs <= 0) {
    return [{ offsetPercent: 0, atMs: domainStartMs, label: "0" }];
  }
  const step = niceStep(domainMs);
  const ticks: TimelineTick[] = [];
  for (let offset = 0; offset <= domainMs + 1; offset += step) {
    ticks.push({
      offsetPercent: clampPercent((offset / domainMs) * 100),
      atMs: domainStartMs + offset,
      label: formatOffset(offset),
    });
    if (ticks.length > TARGET_TICKS * 3) break;
  }
  return ticks;
}

// ── Run execution-event timeline (the Gantt) ─────────────────────────────────

export type RunTimelineEventInput = {
  event_seq?: number | null;
  event_type?: string | null;
  phase?: string | null;
  lane?: string | null;
  tool_name?: string | null;
  error_code?: string | null;
  ts?: string | number | null;
  duration_ms?: number | string | null;
  workflow_frame_id?: string | null;
  workflow_node_id?: string | null;
  workflow_attempt?: number | null;
};

export type TimelineSpanKind = "span" | "instant" | "bucket";

export type TimelineSpan = {
  key: string;
  kind: TimelineSpanKind;
  eventSeq: number | null;
  eventType: string;
  toolName: string | null;
  errorCode: string | null;
  workflowFrameId: string | null;
  workflowNodeId: string | null;
  workflowAttempt: number | null;
  startMs: number;
  endMs: number;
  /** Measured duration; null for instants (never inferred from layout). */
  durationMs: number | null;
  offsetPercent: number;
  /** Zero for instants — the component renders those as markers. */
  widthPercent: number;
  /** >1 only for buckets. */
  count: number;
  label: string;
};

export type TimelineRow = {
  key: string;
  phase: string | null;
  lane: string | null;
  label: string;
  spans: TimelineSpan[];
  /** Sum of measured durations in this row; excludes instants. */
  measuredMs: number;
  eventCount: number;
  bucketed: boolean;
};

export type RunTimeline = {
  rows: TimelineRow[];
  ticks: TimelineTick[];
  domainStartMs: number;
  domainEndMs: number;
  domainMs: number;
  totalEvents: number;
  measuredEvents: number;
  instantEvents: number;
  /** Events with no usable `ts`; laid out nowhere and reported instead. */
  droppedEvents: number;
  /** Events clipped away by an active zoom window. */
  windowedOutEvents: number;
  degraded: boolean;
  notes: string[];
  empty: boolean;
};

export type BuildRunTimelineOptions = {
  /** Zoom. Spans outside are dropped; spans straddling an edge are clipped. */
  window?: TimeWindow | null;
  maxSpansPerRow?: number;
  /** Set when the caller hit the API page limit, so the note can say so. */
  truncatedAtLimit?: boolean;
};

const UNGROUPED = "—";

function rowLabel(phase: string | null, lane: string | null): string {
  if (phase && lane) return `${phase} · ${lane}`;
  return phase ?? lane ?? "ungrouped";
}

function text<T>(value: T): string | null {
  if (!isStringValue(value)) return null;
  const trimmed = value.trim();
  return trimmed ? trimmed : null;
}

type StagedEvent = {
  seq: number | null;
  eventType: string;
  phase: string | null;
  lane: string | null;
  toolName: string | null;
  errorCode: string | null;
  workflowFrameId: string | null;
  workflowNodeId: string | null;
  workflowAttempt: number | null;
  startMs: number;
  endMs: number;
  durationMs: number | null;
  index: number;
};

export function buildRunTimeline(
  events: readonly RunTimelineEventInput[] | null | undefined,
  options: BuildRunTimelineOptions = {},
): RunTimeline {
  const maxSpansPerRow = options.maxSpansPerRow ?? DEFAULT_MAX_SPANS_PER_ROW;
  const notes: string[] = [];
  const source = Array.isArray(events) ? events : [];

  let dropped = 0;
  let negativeDurations = 0;
  const staged: StagedEvent[] = [];

  source.forEach((event, index) => {
    const startMs = parseEpochMs(event?.ts);
    if (startMs == null) {
      dropped += 1;
      return;
    }
    const rawDuration = event?.duration_ms;
    const numericDuration = isStringValue(rawDuration) ? Number(rawDuration) : rawDuration;
    if (isNumberValue(numericDuration) && Number.isFinite(numericDuration) && numericDuration < 0) {
      negativeDurations += 1;
    }
    const durationMs = parseDurationMs(rawDuration);
    staged.push({
      seq: isNumberValue(event?.event_seq) ? event.event_seq : null,
      eventType: text(event?.event_type) ?? "event",
      phase: text(event?.phase),
      lane: text(event?.lane),
      toolName: text(event?.tool_name),
      errorCode: text(event?.error_code),
      workflowFrameId: text(event?.workflow_frame_id),
      workflowNodeId: text(event?.workflow_node_id),
      workflowAttempt:
        isNumberValue(event?.workflow_attempt) && Number.isInteger(event.workflow_attempt)
          ? event.workflow_attempt
          : null,
      startMs,
      endMs: startMs + (durationMs ?? 0),
      durationMs,
      index,
    });
  });

  if (dropped > 0) {
    notes.push(
      `${dropped} event${dropped === 1 ? "" : "s"} had no usable timestamp and are not placed on the axis.`,
    );
  }
  if (negativeDurations > 0) {
    notes.push(
      `${negativeDurations} event${negativeDurations === 1 ? "" : "s"} reported a negative duration and are drawn as instants.`,
    );
  }
  if (options.truncatedAtLimit) {
    notes.push("Only the most recent page of events was loaded; earlier events are not shown.");
  }

  if (staged.length === 0) {
    const now = 0;
    return {
      rows: [],
      ticks: buildTicks(now, 0),
      domainStartMs: now,
      domainEndMs: now,
      domainMs: 0,
      totalEvents: source.length,
      measuredEvents: 0,
      instantEvents: 0,
      droppedEvents: dropped,
      windowedOutEvents: 0,
      degraded: notes.length > 0,
      notes,
      empty: true,
    };
  }

  // Clock skew: events are ordered by (start, seq), not by arrival.
  staged.sort((a, b) => {
    if (a.startMs !== b.startMs) return a.startMs - b.startMs;
    if (a.seq != null && b.seq != null && a.seq !== b.seq) return a.seq - b.seq;
    return a.index - b.index;
  });

  const naturalStart = staged[0].startMs;
  const naturalEnd = staged.reduce((max, item) => Math.max(max, item.endMs), naturalStart);

  const window = options.window ?? null;
  let domainStartMs = window ? Math.min(window.startMs, window.endMs) : naturalStart;
  let domainEndMs = window ? Math.max(window.startMs, window.endMs) : naturalEnd;

  let windowedOut = 0;
  const visible = staged.filter((item) => {
    if (!window) return true;
    const inside = item.endMs >= domainStartMs && item.startMs <= domainEndMs;
    if (!inside) windowedOut += 1;
    return inside;
  });

  if (window && windowedOut > 0) {
    notes.push(
      `${windowedOut} event${windowedOut === 1 ? "" : "s"} fall outside the zoom window.`,
    );
  }

  if (visible.length === 0) {
    return {
      rows: [],
      ticks: buildTicks(domainStartMs, Math.max(0, domainEndMs - domainStartMs)),
      domainStartMs,
      domainEndMs,
      domainMs: Math.max(0, domainEndMs - domainStartMs),
      totalEvents: source.length,
      measuredEvents: 0,
      instantEvents: 0,
      droppedEvents: dropped,
      windowedOutEvents: windowedOut,
      degraded: true,
      notes,
      empty: true,
    };
  }

  let domainMs = domainEndMs - domainStartMs;
  if (domainMs <= 0) {
    // Every event landed on the same millisecond. Give the axis a synthetic
    // width so nothing divides by zero, and say so rather than implying the
    // spacing means anything.
    domainMs = 1;
    domainEndMs = domainStartMs + 1;
    notes.push("All events share one timestamp; the axis is not to scale.");
  }

  const grouped = new Map<string, StagedEvent[]>();
  for (const item of visible) {
    const key = `${item.phase ?? UNGROUPED}::${item.lane ?? UNGROUPED}`;
    const bucket = grouped.get(key);
    if (bucket) bucket.push(item);
    else grouped.set(key, [item]);
  }

  let measuredEvents = 0;
  let instantEvents = 0;
  let anyBucketed = false;

  const rows: TimelineRow[] = [];
  for (const [key, items] of grouped) {
    const phase = items[0].phase;
    const lane = items[0].lane;
    const measuredMs = items.reduce((sum, item) => sum + (item.durationMs ?? 0), 0);
    for (const item of items) {
      if (item.durationMs == null) instantEvents += 1;
      else measuredEvents += 1;
    }

    const bucketed = items.length > maxSpansPerRow;
    if (bucketed) anyBucketed = true;

    const spans = bucketed
      ? bucketSpans(items, domainStartMs, domainMs, maxSpansPerRow)
      : items.map((item) => toSpan(item, domainStartMs, domainMs, domainEndMs));

    rows.push({
      key,
      phase,
      lane,
      label: rowLabel(phase, lane),
      spans,
      measuredMs,
      eventCount: items.length,
      bucketed,
    });
  }

  // Rows in first-activity order so reading top-to-bottom follows the run.
  rows.sort((a, b) => {
    const aStart = a.spans.length ? a.spans[0].startMs : Number.MAX_SAFE_INTEGER;
    const bStart = b.spans.length ? b.spans[0].startMs : Number.MAX_SAFE_INTEGER;
    if (aStart !== bStart) return aStart - bStart;
    return a.label.localeCompare(b.label);
  });

  if (anyBucketed) {
    notes.push(
      `Dense rows are grouped into time buckets to stay under ${maxSpansPerRow} bars; zoom in for individual events.`,
    );
  }

  return {
    rows,
    ticks: buildTicks(domainStartMs, domainMs),
    domainStartMs,
    domainEndMs,
    domainMs,
    totalEvents: source.length,
    measuredEvents,
    instantEvents,
    droppedEvents: dropped,
    windowedOutEvents: windowedOut,
    degraded: notes.length > 0,
    notes,
    empty: false,
  };
}

function toSpan(
  item: StagedEvent,
  domainStartMs: number,
  domainMs: number,
  domainEndMs: number,
): TimelineSpan {
  const clippedStart = Math.max(item.startMs, domainStartMs);
  const clippedEnd = Math.min(item.endMs, domainEndMs);
  let offsetPercent = clampPercent(((clippedStart - domainStartMs) / domainMs) * 100);

  const isInstant = item.durationMs == null;
  let widthPercent = 0;
  if (!isInstant) {
    const visibleMs = Math.max(0, clippedEnd - clippedStart);
    widthPercent = Math.min(100, Math.max((visibleMs / domainMs) * 100, MIN_SPAN_PERCENT));
    // A measured span at the very end of the axis is nudged left rather than
    // shrunk away: keeping the visibility floor matters more than sub-pixel
    // start fidelity, and shrinking to zero would make it read as an instant.
    if (offsetPercent + widthPercent > 100) {
      offsetPercent = Math.max(0, 100 - widthPercent);
    }
  }

  return {
    key: `${item.seq ?? `i${item.index}`}-${item.eventType}`,
    kind: isInstant ? "instant" : "span",
    eventSeq: item.seq,
    eventType: item.eventType,
    toolName: item.toolName,
    errorCode: item.errorCode,
    workflowFrameId: item.workflowFrameId,
    workflowNodeId: item.workflowNodeId,
    workflowAttempt: item.workflowAttempt,
    startMs: item.startMs,
    endMs: item.endMs,
    durationMs: item.durationMs,
    offsetPercent,
    widthPercent,
    count: 1,
    label: item.toolName ? `${item.eventType} · ${item.toolName}` : item.eventType,
  };
}

function bucketSpans(
  items: StagedEvent[],
  domainStartMs: number,
  domainMs: number,
  maxSpansPerRow: number,
): TimelineSpan[] {
  const bucketMs = domainMs / maxSpansPerRow;
  const buckets = new Map<number, StagedEvent[]>();
  for (const item of items) {
    const index = Math.min(
      maxSpansPerRow - 1,
      Math.max(0, Math.floor((item.startMs - domainStartMs) / bucketMs)),
    );
    const bucket = buckets.get(index);
    if (bucket) bucket.push(item);
    else buckets.set(index, [item]);
  }

  return [...buckets.entries()]
    .sort((a, b) => a[0] - b[0])
    .map(([index, members]) => {
      const measured = members.reduce((sum, item) => sum + (item.durationMs ?? 0), 0);
      const anyMeasured = members.some((item) => item.durationMs != null);
      const startMs = domainStartMs + index * bucketMs;
      const errored = members.find((item) => item.errorCode);
      const frameIds = new Set(members.map((item) => item.workflowFrameId).filter(Boolean));
      const nodeIds = new Set(members.map((item) => item.workflowNodeId).filter(Boolean));
      const attempts = new Set(members.map((item) => item.workflowAttempt).filter((value) => value != null));
      return {
        key: `bucket-${index}`,
        kind: "bucket" as const,
        eventSeq: members[0].seq,
        eventType: `${members.length} events`,
        toolName: null,
        errorCode: errored?.errorCode ?? null,
        workflowFrameId: frameIds.size === 1 ? [...frameIds][0] ?? null : null,
        workflowNodeId: nodeIds.size === 1 ? [...nodeIds][0] ?? null : null,
        workflowAttempt: attempts.size === 1 ? [...attempts][0] ?? null : null,
        startMs,
        endMs: startMs + bucketMs,
        durationMs: anyMeasured ? measured : null,
        offsetPercent: clampPercent((index / maxSpansPerRow) * 100),
        widthPercent: Math.max((1 / maxSpansPerRow) * 100, MIN_SPAN_PERCENT),
        count: members.length,
        label: `${members.length} events · ${formatDuration(anyMeasured ? measured : null)}`,
      };
    });
}

// ── Cross-run grid ───────────────────────────────────────────────────────────

export type RunGridRunInput = {
  id?: string | null;
  status?: string | null;
  started_at?: string | number | null;
  finished_at?: string | number | null;
  summary?: string | null;
};

export type RunGridRow = {
  id: string;
  status: string;
  startedMs: number;
  endedMs: number;
  /** null while the run is still open — no end time has been recorded. */
  durationMs: number | null;
  offsetPercent: number;
  widthPercent: number;
  open: boolean;
  summary: string | null;
};

export type RunGrid = {
  rows: RunGridRow[];
  ticks: TimelineTick[];
  domainStartMs: number;
  domainEndMs: number;
  domainMs: number;
  totalRuns: number;
  droppedRuns: number;
  openRuns: number;
  degraded: boolean;
  notes: string[];
  empty: boolean;
};

export type BuildRunGridOptions = {
  /** Clock for open runs; injected so tests are deterministic. */
  nowMs?: number;
  maxRows?: number;
};

export function buildRunGrid(
  runs: readonly RunGridRunInput[] | null | undefined,
  options: BuildRunGridOptions = {},
): RunGrid {
  const source = Array.isArray(runs) ? runs : [];
  const notes: string[] = [];
  const maxRows = options.maxRows ?? 50;

  let dropped = 0;
  const staged: {
    id: string;
    status: string;
    startedMs: number;
    endedMs: number;
    durationMs: number | null;
    open: boolean;
    summary: string | null;
  }[] = [];

  for (const run of source) {
    const id = text(run?.id);
    const startedMs = parseEpochMs(run?.started_at);
    if (!id || startedMs == null) {
      dropped += 1;
      continue;
    }
    const finishedMs = parseEpochMs(run?.finished_at);
    const open = finishedMs == null;
    staged.push({
      id,
      status: text(run?.status) ?? "unknown",
      startedMs,
      endedMs: finishedMs ?? startedMs,
      durationMs: finishedMs == null ? null : Math.max(0, finishedMs - startedMs),
      open,
      summary: text(run?.summary),
    });
  }

  if (dropped > 0) {
    notes.push(
      `${dropped} run${dropped === 1 ? "" : "s"} had no id or start time and are omitted from the grid.`,
    );
  }

  if (staged.length === 0) {
    return {
      rows: [],
      ticks: buildTicks(0, 0),
      domainStartMs: 0,
      domainEndMs: 0,
      domainMs: 0,
      totalRuns: source.length,
      droppedRuns: dropped,
      openRuns: 0,
      degraded: notes.length > 0,
      notes,
      empty: true,
    };
  }

  staged.sort((a, b) => b.startedMs - a.startedMs);
  const limited = staged.slice(0, maxRows);
  if (staged.length > limited.length) {
    notes.push(`Showing the ${limited.length} most recent runs of ${staged.length}.`);
  }

  const nowMs = options.nowMs ?? limited.reduce((max, run) => Math.max(max, run.endedMs), 0);
  const openRuns = limited.filter((run) => run.open).length;
  if (openRuns > 0) {
    notes.push(
      `${openRuns} run${openRuns === 1 ? " is" : "s are"} still open; their bars extend to now and are not a measured duration.`,
    );
  }

  const domainStartMs = limited.reduce((min, run) => Math.min(min, run.startedMs), limited[0].startedMs);
  const rawEnd = limited.reduce(
    (max, run) => Math.max(max, run.open ? Math.max(nowMs, run.startedMs) : run.endedMs),
    domainStartMs,
  );
  let domainEndMs = rawEnd;
  let domainMs = domainEndMs - domainStartMs;
  if (domainMs <= 0) {
    domainMs = 1;
    domainEndMs = domainStartMs + 1;
    notes.push("All runs share one timestamp; the axis is not to scale.");
  }

  const rows: RunGridRow[] = limited.map((run) => {
    const effectiveEnd = run.open ? Math.max(nowMs, run.startedMs) : run.endedMs;
    let offsetPercent = clampPercent(((run.startedMs - domainStartMs) / domainMs) * 100);
    const widthPercent = Math.min(
      100,
      Math.max(
        ((Math.min(effectiveEnd, domainEndMs) - run.startedMs) / domainMs) * 100,
        MIN_SPAN_PERCENT,
      ),
    );
    // Same rule as the run timeline: preserve the visible minimum by shifting
    // the bar left, so a very short run never disappears off the right edge.
    if (offsetPercent + widthPercent > 100) {
      offsetPercent = Math.max(0, 100 - widthPercent);
    }
    return {
      id: run.id,
      status: run.status,
      startedMs: run.startedMs,
      endedMs: effectiveEnd,
      durationMs: run.durationMs,
      offsetPercent,
      widthPercent,
      open: run.open,
      summary: run.summary,
    };
  });

  return {
    rows,
    ticks: buildTicks(domainStartMs, domainMs),
    domainStartMs,
    domainEndMs,
    domainMs,
    totalRuns: source.length,
    droppedRuns: dropped,
    openRuns,
    degraded: notes.length > 0,
    notes,
    empty: false,
  };
}

// ── Status presentation ──────────────────────────────────────────────────────

/**
 * Non-colour status encoding. Every status carries a glyph and a word so the
 * grid stays readable without colour vision.
 */
export function runStatusGlyph(status: string): string {
  switch (status) {
    case "success":
      return "✓";
    case "error":
      return "✕";
    case "cancelled":
      return "⊘";
    case "waiting":
      return "⏸";
    case "running":
      return "▶";
    default:
      return "•";
  }
}
