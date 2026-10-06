// Scale and label arithmetic for the ```viz charts. Pure, so it is tested
// without a DOM. This file stays `.ts` for `--experimental-strip-types`.

export type NumericDomain = { min: number; max: number; ticks: number[] };

// d3's tick increment: round the raw step to 1, 2, 5, or 10 times a power of
// ten, choosing by geometric midpoints so the axis neither overshoots nor
// crowds.
function niceStep(span: number, count: number): number {
  const raw = span / Math.max(1, count);
  const magnitude = 10 ** Math.floor(Math.log10(raw));
  const error = raw / magnitude;
  const factor = error >= Math.sqrt(50) ? 10 : error >= Math.sqrt(10) ? 5 : error >= Math.sqrt(2) ? 2 : 1;
  return factor * magnitude;
}

/**
 * Domain that always contains zero (bars grow from one baseline; lines share
 * the convention so a dip below zero reads honestly) with round tick values.
 */
export function zeroBasedDomain(values: readonly (number | null)[], tickCount = 4): NumericDomain {
  const finite = values.filter((value): value is number => value !== null && Number.isFinite(value));
  let low = Math.min(0, ...finite);
  let high = Math.max(0, ...finite);
  if (low === high) high = low + 1;
  const step = niceStep(high - low, tickCount);
  low = Math.floor(low / step) * step;
  high = Math.ceil(high / step) * step;
  const ticks: number[] = [];
  for (let tick = low; tick <= high + step / 2; tick += step) {
    // Round away float drift such as 0.30000000000000004.
    ticks.push(Number(tick.toPrecision(12)));
  }
  return { min: low, max: high, ticks };
}

export function scaleLinear(domain: NumericDomain, rangeStart: number, rangeEnd: number) {
  const span = domain.max - domain.min;
  return (value: number) => rangeStart + ((value - domain.min) / span) * (rangeEnd - rangeStart);
}

const compact = new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });
const plain = new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 });

/** 1,284 below ten thousand; 12.9K / 4.2M above. */
export function formatNumber(value: number, unit?: string): string {
  const text = Math.abs(value) >= 10_000 ? compact.format(value) : plain.format(value);
  if (!unit) return text;
  return unit === "%" ? `${text}%` : unit.length <= 1 ? `${unit}${text}` : `${text} ${unit}`;
}

export function formatDelta(delta: number, unit?: string): string {
  const sign = delta > 0 ? "+" : delta < 0 ? "−" : "±";
  return `${sign}${formatNumber(Math.abs(delta), unit)}`;
}

/** Indices of at most `max` evenly spaced labels, always including first and last. */
export function labelIndices(length: number, max: number): number[] {
  if (length <= max) return Array.from({ length }, (_, index) => index);
  const step = (length - 1) / (max - 1);
  const indices = new Set<number>();
  for (let slot = 0; slot < max; slot += 1) indices.add(Math.round(slot * step));
  return [...indices].sort((a, b) => a - b);
}

/** Splits a series into runs of consecutive non-null points so gaps stay gaps. */
export function definedRuns(values: readonly (number | null)[]): { index: number; value: number }[][] {
  const runs: { index: number; value: number }[][] = [];
  let current: { index: number; value: number }[] = [];
  values.forEach((value, index) => {
    if (value === null) {
      if (current.length > 0) runs.push(current);
      current = [];
    } else {
      current.push({ index, value });
    }
  });
  if (current.length > 0) runs.push(current);
  return runs;
}

/** SVG path for a bar with a 4px rounded data end and a square baseline. */
export function barPath(
  orientation: "vertical" | "horizontal",
  baseline: number,
  end: number,
  crossStart: number,
  thickness: number,
): string {
  const length = Math.abs(end - baseline);
  const radius = Math.min(4, thickness / 2, length);
  const dir = end >= baseline ? 1 : -1;
  const a = crossStart;
  const b = crossStart + thickness;
  if (length === 0) return "";
  if (orientation === "vertical") {
    // Data end is at y = end; for positive values (drawn upward) end < baseline.
    const up = end < baseline ? -1 : 1;
    const tip = end;
    return [
      `M${a},${baseline}`,
      `L${a},${tip - up * radius}`,
      `Q${a},${tip} ${a + radius},${tip}`,
      `L${b - radius},${tip}`,
      `Q${b},${tip} ${b},${tip - up * radius}`,
      `L${b},${baseline}`,
      "Z",
    ].join(" ");
  }
  const tip = end;
  return [
    `M${baseline},${a}`,
    `L${tip - dir * radius},${a}`,
    `Q${tip},${a} ${tip},${a + radius}`,
    `L${tip},${b - radius}`,
    `Q${tip},${b} ${tip - dir * radius},${b}`,
    `L${baseline},${b}`,
    "Z",
  ].join(" ");
}
