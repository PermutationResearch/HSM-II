"use client";

import type { ContextSectionUsage, ContextWindowUsage } from "@/app/lib/hsm-api-types";
import { isNumberValue } from "@/app/lib/json-value";
import { cn } from "@/app/lib/utils";

/** Measured category palette — applied in payload order, then cycled. */
const SECTION_COLORS = [
  "#4e85de",
  "#ca6136",
  "#4a9c74",
  "#bf882e",
  "#c65a81",
  "#398123",
  "#8e86e3",
] as const;

const TRACK = "#363635";
const FREE = "#2b2b2a";
const TEXT = "#f0efec";
const MUTED = "#898782";
/** Arc under the compaction threshold — no alarm styling below it. */
const ARC_UNDER = "#4177d0";
/** Arc at/over the threshold — where compaction actually fires. */
const ARC_OVER = "#ca6136";

/** Ring: outer radius 12px at 4.5px stroke → 24x24 footprint centred in a 28x28 box. */
const RING_BOX = 28;
const RING_CENTER = RING_BOX / 2;
const RING_STROKE = 4.5;
const RING_RADIUS = 12 - RING_STROKE / 2;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;

const INTEGERS = new Intl.NumberFormat("en-US");

function formatTokens(n: number): string {
  return INTEGERS.format(Math.max(0, Math.round(n)));
}

function formatPercent(fraction: number): string {
  const pct = fraction * 100;
  if (pct > 0 && pct < 0.1) return "<0.1%";
  return `${pct < 10 ? Math.round(pct * 10) / 10 : Math.round(pct)}%`;
}

type GaugeSection = {
  key: string;
  label: string;
  /** Estimated tokens, proportionally scaled to the exact total when one exists. */
  tokens: number;
  /** Share of the whole context window. */
  fraction: number;
  color: string;
};

type GaugeMetrics = {
  /** `provider_prompt_tokens ?? estimated_prompt_tokens` — the authoritative numerator. */
  used: number;
  window: number;
  /** True only when the provider reported an exact prompt token count. */
  exact: boolean;
  fraction: number;
  threshold: number;
  overThreshold: boolean;
  sections: GaugeSection[];
  freeTokens: number;
  freeFraction: number;
};

function deriveMetrics(usage: ContextWindowUsage): GaugeMetrics | null {
  const windowTokens = usage.window_tokens;
  if (!Number.isFinite(windowTokens) || windowTokens <= 0) return null;

  // Authoritative numerator per contract: the exact provider count when reported, else the estimate.
  const provider = isNumberValue(usage.provider_prompt_tokens) ? usage.provider_prompt_tokens : null;
  const exact = provider !== null;
  const used = Math.max(0, provider ?? usage.estimated_prompt_tokens);
  // No measurable prompt is not an empty context — render nothing rather than a misleading 0% ring.
  if (used <= 0) return null;
  const raw: ContextSectionUsage[] = Array.isArray(usage.sections) ? usage.sections : [];
  const sectionTokens = raw.map((s) => (Number.isFinite(s.tokens) ? Math.max(0, s.tokens) : 0));
  const rawTotal = sectionTokens.reduce((sum, t) => sum + t, 0);
  // Sections are always a chars/4 estimate; when the total is exact, scale the split to match it.
  const scale = exact && rawTotal > 0 ? used / rawTotal : 1;

  const sections = raw.map((s, i) => {
    const tokens = (sectionTokens[i] ?? 0) * scale;
    return {
      key: s.section || `section-${i}`,
      label: s.label || s.section || `Section ${i + 1}`,
      tokens,
      fraction: Math.min(1, tokens / windowTokens),
      color: SECTION_COLORS[i % SECTION_COLORS.length],
    };
  });

  const fraction = Math.min(1, used / windowTokens);
  const threshold = Number.isFinite(usage.compaction_threshold_percent)
    ? Math.min(1, Math.max(0, usage.compaction_threshold_percent))
    : 0.85;

  return {
    used,
    window: windowTokens,
    exact,
    fraction,
    threshold,
    overThreshold: fraction >= threshold,
    sections,
    freeTokens: Math.max(0, windowTokens - used),
    freeFraction: Math.max(0, 1 - fraction),
  };
}

function totalsTooltip(m: GaugeMetrics): string {
  const head = `${m.exact ? "" : "~"}${formatTokens(m.used)} of ${formatTokens(m.window)} tokens (${formatPercent(m.fraction)})`;
  const provenance = m.exact
    ? "exact provider prompt count"
    : "estimated from characters (chars ÷ 4) — not an exact provider count";
  return `${head} — ${provenance}. Compaction fires at ${formatPercent(m.threshold)}.`;
}

function splitTooltip(m: GaugeMetrics): string {
  return m.exact
    ? "Estimated split: per-section values are a chars ÷ 4 estimate, scaled proportionally to the exact provider total."
    : "Estimated split: per-section values and the total are a chars ÷ 4 estimate, not exact provider counts.";
}

/**
 * Compact donut for the run-harness header row. Arc starts at 12 o'clock and sweeps clockwise;
 * the percentage sits beside the ring (nothing fits inside a 24px ring).
 */
export function ContextWindowGaugeBadge({
  usage,
  className,
}: {
  usage: ContextWindowUsage | null | undefined;
  className?: string;
}) {
  const m = usage ? deriveMetrics(usage) : null;
  if (!m) return null;

  return (
    <span
      className={cn("flex shrink-0 items-center gap-1.5", className)}
      title={totalsTooltip(m)}
      role="meter"
      aria-valuemin={0}
      aria-valuemax={m.window}
      aria-valuenow={Math.round(m.used)}
      aria-valuetext={totalsTooltip(m)}
    >
      <svg viewBox={`0 0 ${RING_BOX} ${RING_BOX}`} className="size-7 shrink-0" aria-hidden>
        <circle
          cx={RING_CENTER}
          cy={RING_CENTER}
          r={RING_RADIUS}
          fill="none"
          stroke={TRACK}
          strokeWidth={RING_STROKE}
        />
        {m.fraction > 0 ? (
          <circle
            cx={RING_CENTER}
            cy={RING_CENTER}
            r={RING_RADIUS}
            fill="none"
            stroke={m.overThreshold ? ARC_OVER : ARC_UNDER}
            strokeWidth={RING_STROKE}
            strokeLinecap="round"
            strokeDasharray={RING_CIRCUMFERENCE}
            strokeDashoffset={RING_CIRCUMFERENCE * (1 - m.fraction)}
            transform={`rotate(-90 ${RING_CENTER} ${RING_CENTER})`}
          />
        ) : null}
      </svg>
      <span className="font-mono text-[10px]" style={{ color: TEXT }}>
        {formatPercent(m.fraction)}
      </span>
      {m.exact ? null : (
        <span className="font-mono text-[9px] uppercase tracking-wide" style={{ color: MUTED }}>
          est
        </span>
      )}
    </span>
  );
}

/**
 * Expanded breakdown: one stacked bar over the whole window, a single compaction-threshold mark,
 * and a legend row per prompt section in payload (assembly) order.
 */
export function ContextWindowGaugeBreakdown({
  usage,
  className,
}: {
  usage: ContextWindowUsage | null | undefined;
  className?: string;
}) {
  const m = usage ? deriveMetrics(usage) : null;
  if (!m) return null;

  const thresholdLabel = `Compaction fires at ${formatPercent(m.threshold)} of the window`;
  const split = m.sections.filter((s) => s.tokens > 0);
  // Total reported without section detail: show the total in the ring colour rather than an empty bar
  // that contradicts the ring. No categories are invented.
  const barSegments: Array<{ key: string; fraction: number; color: string }> =
    split.length > 0
      ? split
      : [{ key: "total", fraction: m.fraction, color: m.overThreshold ? ARC_OVER : ARC_UNDER }];
  // Segment boundaries as window fractions. Gaps are drawn over these, never inside the segments:
  // an inner border or min-width would clamp sub-4px sections and make the bar read fuller than the ring.
  const boundaries: number[] = [];
  let cursor = 0;
  for (const s of barSegments) {
    cursor += s.fraction;
    if (cursor < 1) boundaries.push(cursor);
  }

  return (
    <div className={cn("rounded border border-[#2b2b2b] bg-black/50 p-1.5", className)}>
      <div className="mb-1.5 flex items-baseline justify-between gap-2">
        <p className="font-mono text-[9px] uppercase tracking-wide text-[#8ea3bd]">Context window</p>
        <p className="font-mono text-[9px]" style={{ color: MUTED }} title={totalsTooltip(m)}>
          <span style={{ color: TEXT }}>
            {m.exact ? "" : "~"}
            {formatTokens(m.used)}
          </span>
          {" / "}
          {formatTokens(m.window)}
          {m.exact ? " exact" : " est (chars ÷ 4)"}
        </p>
      </div>

      <div className="relative" title={splitTooltip(m)}>
        <div className="flex h-2 w-full overflow-hidden rounded-[3px]" style={{ backgroundColor: TRACK }}>
          {barSegments.map((s) => (
            <div
              key={s.key}
              className="h-full shrink-0"
              style={{ width: `${s.fraction * 100}%`, backgroundColor: s.color }}
            />
          ))}
          <div className="h-full flex-1" style={{ backgroundColor: FREE, minWidth: 0 }} />
        </div>
        {/* 4px gaps in track colour, straddling each boundary. */}
        {boundaries.map((b) => (
          <div
            key={`gap-${b}`}
            className="pointer-events-none absolute top-0 h-2 w-1"
            style={{ left: `calc(${b * 100}% - 2px)`, backgroundColor: TRACK }}
            aria-hidden
          />
        ))}
        {/* Exactly one mark: the threshold where compaction actually fires. */}
        <div
          className="pointer-events-none absolute -top-1 bottom-[-4px] w-px"
          style={{ left: `${m.threshold * 100}%`, backgroundColor: MUTED }}
          aria-hidden
        />
      </div>
      <p className="mt-1.5 font-mono text-[9px]" style={{ color: MUTED }} title={thresholdLabel}>
        {thresholdLabel}
      </p>

      <div className="mt-1.5 space-y-0.5" title={splitTooltip(m)}>
        <p className="font-mono text-[9px] uppercase tracking-wide" style={{ color: MUTED }}>
          {m.sections.length > 0 ? "Estimated split" : "No per-section split reported"}
        </p>
        {m.sections.map((s) => (
          <div key={s.key} className="flex items-center gap-2">
            <span
              className="size-4 shrink-0 rounded-[4px]"
              style={{ backgroundColor: s.color }}
              aria-hidden
            />
            <span className="min-w-0 flex-1 truncate font-mono text-[10px]" style={{ color: TEXT }}>
              {s.label}
            </span>
            <span className="shrink-0 font-mono text-[9px] tabular-nums" style={{ color: MUTED }}>
              ~{formatTokens(s.tokens)} · {formatPercent(s.fraction)}
            </span>
          </div>
        ))}
        <div className="flex items-center gap-2">
          <span className="size-4 shrink-0 rounded-[4px]" style={{ backgroundColor: FREE }} aria-hidden />
          <span className="min-w-0 flex-1 truncate font-mono text-[10px]" style={{ color: MUTED }}>
            Free
          </span>
          <span className="shrink-0 font-mono text-[9px] tabular-nums" style={{ color: MUTED }}>
            {m.exact ? "" : "~"}
            {formatTokens(m.freeTokens)} · {formatPercent(m.freeFraction)}
          </span>
        </div>
      </div>
    </div>
  );
}
