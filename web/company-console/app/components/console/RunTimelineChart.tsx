"use client";

/**
 * Time-proportional presentation for run execution events and the cross-run
 * grid (bead hsm-airflow-primitives-nwy.4).
 *
 * All layout arithmetic lives in `app/lib/run-timeline-model.ts` and is proved
 * by `scripts/run-timeline-model.test.mjs`. This file is presentation only: it
 * never mutates run state, approves work, or writes governance evidence.
 *
 * Accessibility contract held here:
 * - every span is a real <button>, so the axis is keyboard-navigable by default
 * - status and span kind are encoded by shape and text, never by colour alone
 * - each span carries an aria-label stating its kind, offset, and duration
 * - transitions are disabled under prefers-reduced-motion
 */

import { useMemo, useState } from "react";
import Link from "next/link";

import { Badge } from "@/app/components/ui/badge";
import {
  type RunGridRunInput,
  type TimeWindow,
  type TimelineSpan,
  buildRunGrid,
  buildRunTimeline,
  formatDuration,
  runStatusGlyph,
  type RunTimelineEventInput,
} from "@/app/lib/run-timeline-model";
import { companyScopedRunHref } from "@/app/lib/company-scoped-routes";

// ── shared pieces ────────────────────────────────────────────────────────────

type Tick = { offsetPercent: number; atMs: number; label: string };

function AxisTicks({ ticks }: { ticks: Tick[] }) {
  return (
    <div className="relative h-4 border-b border-admin-border/60" aria-hidden>
      {ticks.map((tick, index) => (
        <span
          key={`${tick.atMs}-${tick.label}`}
          className={[
            "absolute top-0 font-mono text-[9px] text-muted-foreground",
            // The first and last labels sit ON the chart edges, so centring them
            // pushes half the glyphs outside the plot and they get clipped.
            // Anchor the ends inward and centre only the interior ticks.
            index === 0
              ? "translate-x-0"
              : index === ticks.length - 1
                ? "-translate-x-full"
                : "-translate-x-1/2",
          ].join(" ")}
          style={{ left: `${tick.offsetPercent}%` }}
        >
          {tick.label}
        </span>
      ))}
    </div>
  );
}

/**
 * Vertical rules under the bars, one per axis tick.
 *
 * Without these a bar is a floating rectangle: you can see that one run is
 * longer than another but not *when* either started, because there is nothing
 * to read its edges against. Offsets come from the same tick objects the axis
 * labels use, so a rule cannot drift from the label above it.
 */
function GridLines({ ticks }: { ticks: Tick[] }) {
  return (
    <div className="pointer-events-none absolute inset-0 overflow-hidden rounded" aria-hidden>
      {ticks.map((tick, index) =>
        index === 0 ? null : (
          <span
            key={`grid-${tick.atMs}`}
            className="absolute inset-y-0 w-px bg-admin-border/35"
            style={{ left: `${tick.offsetPercent}%` }}
          />
        ),
      )}
    </div>
  );
}

function DegradedNotes({ notes, label }: { notes: string[]; label: string }) {
  if (notes.length === 0) return null;
  return (
    <div
      className="rounded border border-amber-400/30 bg-amber-400/5 p-2"
      role="note"
      aria-label={label}
    >
      <ul className="space-y-1">
        {notes.map((note) => (
          <li key={note} className="text-[11px] text-amber-100">
            {note}
          </li>
        ))}
      </ul>
    </div>
  );
}

function spanAriaLabel(span: TimelineSpan, offsetMs: number): string {
  const offset = `at ${formatDuration(offsetMs)} into the run`;
  if (span.kind === "instant") {
    return `${span.label}, instant with no measured duration, ${offset}`;
  }
  if (span.kind === "bucket") {
    return `${span.count} events grouped, ${formatDuration(span.durationMs)} measured in total, ${offset}. Activate to zoom into this range.`;
  }
  return `${span.label}, ${formatDuration(span.durationMs)}, ${offset}${
    span.errorCode ? `, error ${span.errorCode}` : ""
  }`;
}

// ── run Gantt ────────────────────────────────────────────────────────────────

export function RunGanttChart({
  events,
  truncatedAtLimit = false,
  selectedFrameId = null,
  onSelectFrame,
}: {
  events: RunTimelineEventInput[];
  truncatedAtLimit?: boolean;
  selectedFrameId?: string | null;
  onSelectFrame?: (frameId: string) => void;
}) {
  const [window, setWindow] = useState<TimeWindow | null>(null);
  const timeline = useMemo(
    () => buildRunTimeline(events, { window, truncatedAtLimit }),
    [events, window, truncatedAtLimit],
  );

  if (timeline.empty) {
    return (
      <div className="space-y-2">
        <DegradedNotes notes={timeline.notes} label="Run timeline caveats" />
        <p className="text-[12px] text-muted-foreground">
          {window
            ? "No execution events fall inside the current zoom window."
            : "No execution events are attached to this run yet."}
        </p>
        {window ? (
          <button
            type="button"
            onClick={() => setWindow(null)}
            className="rounded border border-admin-border px-2 py-1 font-mono text-[10px] text-foreground hover:bg-white/5 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2"
          >
            Reset zoom
          </button>
        ) : null}
      </div>
    );
  }

  return (
    <div className="space-y-3" data-testid="run-gantt-chart">
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant="outline" className="font-mono text-[10px]">
          {formatDuration(timeline.domainMs)} span
        </Badge>
        <Badge variant="secondary" className="font-mono text-[10px]">
          {timeline.measuredEvents} measured
        </Badge>
        <Badge variant="secondary" className="font-mono text-[10px]">
          {timeline.instantEvents} instant
        </Badge>
        {window ? (
          <button
            type="button"
            onClick={() => setWindow(null)}
            className="rounded border border-admin-border px-2 py-1 font-mono text-[10px] text-foreground hover:bg-white/5 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2"
          >
            Reset zoom
          </button>
        ) : null}
      </div>

      <DegradedNotes notes={timeline.notes} label="Run timeline caveats" />

      <div className="overflow-x-auto">
        <div className="min-w-[420px] space-y-2">
          <div className="grid grid-cols-[9rem_1fr] gap-2">
            <span className="font-mono text-[9px] uppercase text-muted-foreground">phase · lane</span>
            <AxisTicks ticks={timeline.ticks} />
          </div>

          {timeline.rows.map((row) => (
            <div key={row.key} className="grid grid-cols-[9rem_1fr] items-center gap-2">
              <div className="min-w-0">
                <p className="truncate font-mono text-[10px] text-foreground" title={row.label}>
                  {row.label}
                </p>
                <p className="font-mono text-[9px] text-muted-foreground">
                  {row.eventCount} ev · {formatDuration(row.measuredMs)}
                  {row.bucketed ? " · bucketed" : ""}
                </p>
              </div>

              <ul
                className="relative h-7 rounded border border-admin-border/50 bg-black/20"
                aria-label={`${row.label} timeline`}
              >
                {row.spans.map((span) => {
                  const offsetMs = span.startMs - timeline.domainStartMs;
                  const isInstant = span.kind === "instant";
                  const isBucket = span.kind === "bucket";
                  return (
                    <li
                      key={span.key}
                      className="absolute inset-y-0"
                      style={{
                        left: `${span.offsetPercent}%`,
                        width: isInstant ? undefined : `${span.widthPercent}%`,
                      }}
                    >
                      <button
                        type="button"
                        aria-current={
                          span.workflowFrameId && span.workflowFrameId === selectedFrameId
                            ? "true"
                            : undefined
                        }
                        aria-label={spanAriaLabel(span, offsetMs)}
                        title={spanAriaLabel(span, offsetMs)}
                        onClick={
                          isBucket
                            ? () => setWindow({ startMs: span.startMs, endMs: span.endMs })
                            : span.workflowFrameId && onSelectFrame
                              ? () => onSelectFrame(span.workflowFrameId!)
                              : undefined
                        }
                        className={
                          isInstant
                            ? // Instants are diamond markers, never bars: their
                              // width is not measured, so they must not read as one.
                              "absolute left-0 top-1/2 size-2 -translate-x-1/2 -translate-y-1/2 rotate-45 border border-sky-300 bg-sky-300/70 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2"
                            : [
                                "h-full w-full rounded-[2px] border transition-colors motion-reduce:transition-none",
                                "focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2",
                                span.errorCode
                                  ? "border-destructive/70 bg-destructive/40 hover:bg-destructive/55"
                                  : isBucket
                                    ? "border-foreground/40 bg-foreground/25 hover:bg-foreground/35"
                                    : "border-emerald-400/60 bg-emerald-400/30 hover:bg-emerald-400/45",
                              ].join(" ")
                        }
                      >
                        {isInstant ? null : (
                          <span className="sr-only">
                            {span.errorCode ? "failed step" : isBucket ? "grouped events" : "step"}
                          </span>
                        )}
                      </button>
                    </li>
                  );
                })}
              </ul>
            </div>
          ))}
        </div>
      </div>

      <p className="font-mono text-[9px] text-muted-foreground">
        ◆ instant (no measured duration) · ▬ measured span · activate a grouped bar to zoom
      </p>
    </div>
  );
}

// ── cross-run grid ───────────────────────────────────────────────────────────

export function RunGridChart({
  runs,
  nowMs,
  companySlug,
}: {
  runs: RunGridRunInput[];
  nowMs?: number;
  companySlug: string;
}) {
  const grid = useMemo(() => buildRunGrid(runs, { nowMs }), [runs, nowMs]);

  if (grid.empty) {
    return (
      <div className="space-y-2">
        <DegradedNotes notes={grid.notes} label="Run grid caveats" />
        <p className="text-[12px] text-muted-foreground">
          No runs with a recorded start time are available for this company yet.
        </p>
      </div>
    );
  }

  return (
    <div className="space-y-3" data-testid="run-grid-chart">
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant="outline" className="font-mono text-[10px]">
          {formatDuration(grid.domainMs)} window
        </Badge>
        <Badge variant="secondary" className="font-mono text-[10px]">
          {grid.rows.length} runs
        </Badge>
        {grid.openRuns > 0 ? (
          <Badge variant="secondary" className="font-mono text-[10px]">
            {grid.openRuns} open
          </Badge>
        ) : null}
      </div>

      <DegradedNotes notes={grid.notes} label="Run grid caveats" />

      <div className="overflow-x-auto">
        <div className="min-w-[420px] space-y-1">
          <div className="grid grid-cols-[11rem_1fr] gap-2">
            <span className="font-mono text-[9px] uppercase text-muted-foreground">run · status</span>
            <AxisTicks ticks={grid.ticks} />
          </div>

          {grid.rows.map((row, rowIndex) => (
            <div
              key={row.id}
              className={[
                "group grid grid-cols-[11rem_1fr] items-center gap-2 rounded",
                // Banding. Fifty rows of identical background make it easy to
                // read a bar against the wrong label; the stripe gives the eye a
                // rail to follow across the full width.
                rowIndex % 2 === 1 ? "bg-foreground/[0.02]" : "",
              ].join(" ")}
            >
              <Link
                href={companyScopedRunHref(companySlug, row.id)}
                className="min-w-0 rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2"
              >
                <p className="truncate font-mono text-[10px] text-foreground">
                  <span aria-hidden>{runStatusGlyph(row.status)}</span> {row.id.slice(0, 8)}
                </p>
                <p className="font-mono text-[9px] text-muted-foreground">
                  {row.status} · {row.open ? "open" : formatDuration(row.durationMs)}
                </p>
              </Link>

              <div className="relative h-6 rounded border border-admin-border/50 bg-black/20">
                <GridLines ticks={grid.ticks} />
                <Link
                  href={companyScopedRunHref(companySlug, row.id)}
                  aria-label={`Run ${row.id.slice(0, 8)}, status ${row.status}, ${
                    row.open
                      ? "still open with no measured duration"
                      : `duration ${formatDuration(row.durationMs)}`
                  }`}
                  // A sub-second run is a ~3px sliver at this scale — correct,
                  // but too small to read. Hover states the duration rather than
                  // making the bar lie about its length.
                  title={`${row.id.slice(0, 8)} · ${row.status} · ${
                    row.open ? "open, no measured duration" : formatDuration(row.durationMs)
                  }`}
                  className={[
                    "absolute inset-y-0 rounded-[2px] border transition-colors motion-reduce:transition-none",
                    "focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2",
                    // Keeps a hairline bar clickable: the hit area grows on
                    // hover/focus without changing the rendered geometry.
                    "min-w-[3px] hover:z-10",
                    row.status === "error"
                      ? "border-destructive/70 bg-destructive/40 hover:bg-destructive/55"
                      : row.open
                        ? // Open runs are hatched, not solid: the bar reaches
                          // "now" but no duration has actually been measured.
                          "border-dashed border-foreground/50 bg-foreground/15 hover:bg-foreground/25"
                        : "border-emerald-400/60 bg-emerald-400/30 hover:bg-emerald-400/45",
                  ].join(" ")}
                  style={{ left: `${row.offsetPercent}%`, width: `${row.widthPercent}%` }}
                />
              </div>
            </div>
          ))}

          {/*
            Repeat the scale under the plot. With fifty rows the header axis has
            scrolled well out of view by the time you reach the bottom, so the
            bars down there had nothing to be read against.
          */}
          <div className="grid grid-cols-[11rem_1fr] gap-2 pt-1">
            <span aria-hidden />
            <div className="relative h-4 border-t border-admin-border/60" aria-hidden>
              {grid.ticks.map((tick, index) => (
                <span
                  key={`foot-${tick.atMs}`}
                  className={[
                    "absolute top-0.5 font-mono text-[9px] text-muted-foreground",
                    index === 0
                      ? "translate-x-0"
                      : index === grid.ticks.length - 1
                        ? "-translate-x-full"
                        : "-translate-x-1/2",
                  ].join(" ")}
                  style={{ left: `${tick.offsetPercent}%` }}
                >
                  {tick.label}
                </span>
              ))}
            </div>
          </div>
        </div>
      </div>

      <p className="font-mono text-[9px] text-muted-foreground">
        ▬ measured duration · ▭ dashed = still open, extends to now · glyphs encode status without colour
        · vertical rules mark the axis ticks · elapsed time is measured from the first run in the window
      </p>
    </div>
  );
}
