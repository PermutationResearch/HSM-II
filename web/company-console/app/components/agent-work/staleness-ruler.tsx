"use client";

import { formatMinutes, rulerPosition, type HeldTask, type RulerMark } from "@/app/lib/agent-work";
import { cn } from "@/app/lib/utils";
import { PACE_FILL, PACE_LABEL, SectionLabel } from "./parts";

const MARK = 8;
const GAP = 3;

const AXIS = [
  { label: "1 h", minutes: 60 },
  { label: "1 d", minutes: 60 * 24 },
  { label: "7 d", minutes: 60 * 24 * 7 },
  { label: "30 d", minutes: 60 * 24 * 30 },
  { label: "90 d", minutes: 60 * 24 * 90 },
];

function percent(position: number) {
  return `${(position * 100).toFixed(2)}%`;
}

/**
 * Every held task on one line of time: left is "updated minutes ago", right is
 * "untouched for months". The two thresholds are the ledger's own, so the
 * shaded zone is exactly where a task starts to count as stalled.
 */
export function StalenessRuler({
  marks,
  quietAfter,
  stalledAfter,
  selectedId,
  onSelect,
}: {
  marks: RulerMark[];
  quietAfter?: number;
  stalledAfter?: number;
  selectedId: string | null;
  onSelect: (task: HeldTask) => void;
}) {
  if (marks.length === 0) return null;
  const tallest = marks.reduce((max, mark) => Math.max(max, mark.level), 0);
  const plotHeight = Math.max(44, (tallest + 1) * (MARK + GAP) + 18);
  const oldest = marks.reduce((max, mark) => Math.max(max, mark.task.ageMinutes ?? 0), 0);
  const stalledAt = stalledAfter === undefined ? undefined : rulerPosition(stalledAfter);
  const quietAt = quietAfter === undefined ? undefined : rulerPosition(quietAfter);

  return (
    <section aria-label="Time since each held task was last updated" data-testid="agent-work-ruler">
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
        <SectionLabel>Time since last update</SectionLabel>
        <p className="text-xs text-muted-foreground">
          {marks.length} held · oldest untouched for {formatMinutes(oldest)}
        </p>
      </div>

      <div className="mx-1.5 mt-3">
        <div className="relative" style={{ height: plotHeight }}>
          {stalledAt !== undefined ? (
            <div
              aria-hidden
              className="absolute inset-y-0 right-[-6px] rounded-sm bg-destructive/[0.05]"
              style={{ left: percent(stalledAt) }}
            />
          ) : null}
          {quietAt !== undefined && quietAfter !== undefined ? (
            <div
              aria-hidden
              className="absolute inset-y-0 border-l border-dashed border-admin-border"
              style={{ left: percent(quietAt) }}
            >
              <span className="absolute left-1.5 top-0 whitespace-nowrap font-mono text-[10px] text-muted-foreground">
                quiet {formatMinutes(quietAfter)}
              </span>
            </div>
          ) : null}
          {stalledAt !== undefined && stalledAfter !== undefined ? (
            <div
              aria-hidden
              className="absolute inset-y-0 border-l border-dashed border-destructive/50"
              style={{ left: percent(stalledAt) }}
            >
              <span className="absolute left-1.5 top-3.5 whitespace-nowrap font-mono text-[10px] text-muted-foreground sm:top-0">
                stalled {formatMinutes(stalledAfter)}
              </span>
            </div>
          ) : null}

          {marks.map((mark) => {
            const selected = mark.task.id === selectedId;
            return (
              <button
                key={mark.task.id}
                type="button"
                onClick={() => onSelect(mark.task)}
                title={`${mark.task.id} · ${mark.task.title}`}
                aria-label={`${mark.task.title}, ${PACE_LABEL[mark.task.pace]}, ${formatMinutes(mark.task.ageMinutes)} since update`}
                aria-pressed={selected}
                className={cn(
                  "absolute -translate-x-1/2 rounded-[2px] outline-none transition-transform duration-150 ease-out hover:scale-150 focus-visible:scale-150 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-1 focus-visible:ring-offset-background",
                  PACE_FILL[mark.task.pace],
                  selected &&
                    "scale-150 ring-2 ring-foreground ring-offset-1 ring-offset-background",
                )}
                style={{
                  left: percent(mark.position),
                  bottom: mark.level * (MARK + GAP),
                  width: MARK,
                  height: MARK,
                }}
              />
            );
          })}
        </div>

        <div className="relative h-5 border-t border-admin-border">
          {AXIS.map((tick) => (
            <span
              key={tick.label}
              className="absolute top-0 -translate-x-1/2"
              style={{ left: percent(rulerPosition(tick.minutes)) }}
            >
              <span aria-hidden className="mx-auto block h-1 w-px bg-admin-border" />
              <span className="mt-0.5 block whitespace-nowrap font-mono text-[10px] tabular-nums text-muted-foreground">
                {tick.label}
              </span>
            </span>
          ))}
        </div>
      </div>
    </section>
  );
}
