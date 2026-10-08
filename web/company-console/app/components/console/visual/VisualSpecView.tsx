"use client";

import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { isNumberValue, isStringValue } from "@/app/lib/json-value";
import {
  barPath,
  definedRuns,
  formatDelta,
  formatNumber,
  labelIndices,
  scaleLinear,
  zeroBasedDomain,
} from "./visual-chart-math";
import type { VisualBlock, VisualCell, VisualSeries, VisualSpec } from "./visual-spec";

// Colors come from the `.viz-root` tokens in globals.css (validated
// categorical order, light and dark steps). Text always wears text tokens;
// only marks carry series color.
const seriesColor = (index: number) => `var(--viz-series-${index + 1})`;

const CHART_HEIGHT = 220;
const MARGIN = { top: 12, right: 16, bottom: 28, left: 48 };

function useElementWidth<T extends HTMLElement>(): [React.RefObject<T>, number] {
  const ref = useRef<T>(null);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    const element = ref.current;
    if (!element) return undefined;
    const observer = new ResizeObserver(([entry]) => setWidth(Math.floor(entry.contentRect.width)));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return [ref, width];
}

/** One focus stop per chart; arrow keys move the readout like the pointer does. */
function useActiveIndex(length: number) {
  const [active, setActive] = useState<number | null>(null);
  const onKeyDown = useCallback(
    (event: KeyboardEvent) => {
      if (event.key !== "ArrowRight" && event.key !== "ArrowLeft" && event.key !== "ArrowDown" && event.key !== "ArrowUp") {
        return;
      }
      event.preventDefault();
      const forward = event.key === "ArrowRight" || event.key === "ArrowDown";
      setActive((current) => {
        if (current === null) return forward ? 0 : length - 1;
        return Math.min(length - 1, Math.max(0, current + (forward ? 1 : -1)));
      });
    },
    [length],
  );
  return { active, setActive, onKeyDown, onBlur: () => setActive(null) };
}

function Legend({ series, mark }: { series: readonly VisualSeries[]; mark: "rect" | "line" }) {
  if (series.length < 2) return null;
  return (
    <div role="list" className="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-muted-foreground" aria-label="Legend">
      {series.map((entry, index) => (
        <span role="listitem" key={entry.name} className="inline-flex items-center gap-1.5">
          {mark === "rect" ? (
            <span className="inline-block h-2.5 w-2.5 rounded-[2px]" style={{ background: seriesColor(index) }} />
          ) : (
            <span className="inline-block h-0.5 w-3.5 rounded-full" style={{ background: seriesColor(index) }} />
          )}
          {entry.name}
        </span>
      ))}
    </div>
  );
}

function Readout({
  label,
  rows,
  unit,
  anchor,
  containerWidth,
}: {
  label: string;
  rows: { name: string; value: number | null; index: number }[];
  unit?: string;
  /** x of the hovered position; the readout sits beside it, never on top of the marks. */
  anchor: number;
  containerWidth: number;
}) {
  const leftHalf = anchor <= containerWidth / 2;
  return (
    <div
      role="status"
      className={`pointer-events-none absolute top-1 z-10 min-w-[120px] rounded-md border border-border bg-popover px-2.5 py-1.5 text-[11px] text-popover-foreground shadow-sm ${leftHalf ? "" : "-translate-x-full"}`}
      style={{ left: leftHalf ? anchor + 12 : anchor - 12 }}
    >
      <div className="mb-1 text-muted-foreground">{label}</div>
      {rows.map((row) => (
        <div key={row.name} className="flex items-center gap-2">
          <span className="inline-block h-0.5 w-3 rounded-full" style={{ background: seriesColor(row.index) }} />
          <span className="font-semibold tabular-nums text-foreground">
            {row.value === null ? "—" : formatNumber(row.value, unit)}
          </span>
          {rows.length > 1 ? <span className="text-muted-foreground">{row.name}</span> : null}
        </div>
      ))}
    </div>
  );
}

function DataTable({ head, rows }: { head: readonly string[]; rows: readonly (readonly VisualCell[])[] }) {
  return (
    <div className="max-h-[360px] overflow-auto rounded-md border border-border">
      <table className="w-full border-collapse text-[12px]">
        <thead className="sticky top-0 bg-muted text-left text-muted-foreground">
          <tr>
            {head.map((column) => (
              <th key={column} scope="col" className="px-2.5 py-1.5 font-medium">
                {column}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, rowIndex) => (
            <tr key={rowIndex} className="border-t border-border">
              {row.map((cell, cellIndex) => (
                <td
                  key={cellIndex}
                  className={
                    isNumberValue(cell)
                      ? "px-2.5 py-1.5 text-right tabular-nums text-foreground"
                      : "px-2.5 py-1.5 text-foreground"
                  }
                >
                  {cell === null ? "—" : isNumberValue(cell) ? formatNumber(cell) : cell}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function ChartFrame({
  title,
  table,
  children,
}: {
  title?: string;
  table: { head: string[]; rows: VisualCell[][] };
  children: ReactNode;
}) {
  const [showTable, setShowTable] = useState(false);
  return (
    <figure className="m-0">
      <div className="mb-1.5 flex items-baseline justify-between gap-3">
        {title ? <figcaption className="text-[13px] font-medium text-foreground">{title}</figcaption> : <span />}
        <button
          type="button"
          onClick={() => setShowTable((value) => !value)}
          className="shrink-0 text-[11px] text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
          aria-pressed={showTable}
        >
          {showTable ? "Chart" : "Table"}
        </button>
      </div>
      {showTable ? <DataTable head={table.head} rows={table.rows} /> : children}
    </figure>
  );
}

function YAxis({ ticks, y, width, unit }: { ticks: number[]; y: (value: number) => number; width: number; unit?: string }) {
  return (
    <g aria-hidden="true">
      {ticks.map((tick) => (
        <g key={tick}>
          <line x1={MARGIN.left} x2={width - MARGIN.right} y1={y(tick)} y2={y(tick)} stroke="var(--viz-grid)" strokeWidth={1} />
          <text
            x={MARGIN.left - 8}
            y={y(tick)}
            dy="0.32em"
            textAnchor="end"
            fontSize={10}
            fill="var(--muted-foreground)"
            style={{ fontVariantNumeric: "tabular-nums" }}
          >
            {formatNumber(tick, unit)}
          </text>
        </g>
      ))}
    </g>
  );
}

function VerticalBars({ block }: { block: Extract<VisualBlock, { type: "bar" }> }) {
  const [ref, width] = useElementWidth<HTMLDivElement>();
  const { active, setActive, onKeyDown, onBlur } = useActiveIndex(block.categories.length);
  const domain = zeroBasedDomain(block.series.flatMap((entry) => entry.values));
  const y = scaleLinear(domain, CHART_HEIGHT - MARGIN.bottom, MARGIN.top);
  const plotWidth = Math.max(0, width - MARGIN.left - MARGIN.right);
  const band = plotWidth / block.categories.length;
  const gap = 2;
  const barWidth = Math.max(2, Math.min(24, (band * 0.7 - gap * (block.series.length - 1)) / block.series.length));
  const groupWidth = barWidth * block.series.length + gap * (block.series.length - 1);
  const labels = new Set(labelIndices(block.categories.length, Math.max(2, Math.floor(plotWidth / 56))));
  const tipLabels = block.series.length === 1 && block.categories.length <= 12 && band >= 36;

  return (
    <div ref={ref} className="relative">
      {width > 0 ? (
        <svg
          width={width}
          height={CHART_HEIGHT}
          role="img"
          aria-label={`${block.title ?? "Bar chart"}: ${block.categories.length} categories. Use arrow keys to read values.`}
          tabIndex={0}
          onKeyDown={onKeyDown}
          onBlur={onBlur}
          onPointerLeave={() => setActive(null)}
          className="block outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <YAxis ticks={domain.ticks} y={y} width={width} unit={block.unit} />
          {block.categories.map((category, categoryIndex) => {
            const bandStart = MARGIN.left + band * categoryIndex;
            const groupStart = bandStart + (band - groupWidth) / 2;
            return (
              <g key={`${category}-${categoryIndex}`} opacity={active === null || active === categoryIndex ? 1 : 0.55}>
                {block.series.map((entry, seriesIndex) => {
                  const value = entry.values[categoryIndex];
                  if (value === null) return null;
                  return (
                    <path
                      key={entry.name}
                      d={barPath("vertical", y(0), y(value), groupStart + seriesIndex * (barWidth + gap), barWidth)}
                      fill={seriesColor(seriesIndex)}
                    />
                  );
                })}
                {tipLabels && block.series[0].values[categoryIndex] !== null ? (
                  <text
                    x={bandStart + band / 2}
                    y={y(block.series[0].values[categoryIndex] ?? 0) - 5}
                    textAnchor="middle"
                    fontSize={10}
                    fill="var(--foreground)"
                  >
                    {formatNumber(block.series[0].values[categoryIndex] ?? 0, block.unit)}
                  </text>
                ) : null}
                {labels.has(categoryIndex) ? (
                  <text
                    x={bandStart + band / 2}
                    y={CHART_HEIGHT - MARGIN.bottom + 16}
                    textAnchor="middle"
                    fontSize={10}
                    fill="var(--muted-foreground)"
                  >
                    {category.length > 14 ? `${category.slice(0, 13)}…` : category}
                  </text>
                ) : null}
                <rect
                  x={bandStart}
                  y={MARGIN.top}
                  width={band}
                  height={CHART_HEIGHT - MARGIN.top - MARGIN.bottom}
                  fill="transparent"
                  onPointerEnter={() => setActive(categoryIndex)}
                />
              </g>
            );
          })}
          <line
            x1={MARGIN.left}
            x2={width - MARGIN.right}
            y1={y(0)}
            y2={y(0)}
            stroke="var(--muted-foreground)"
            strokeWidth={1}
            aria-hidden="true"
          />
        </svg>
      ) : (
        <div style={{ height: CHART_HEIGHT }} />
      )}
      {active !== null ? (
        <Readout
          label={block.categories[active]}
          unit={block.unit}
          anchor={MARGIN.left + band * (active + 0.5)}
          containerWidth={width}
          rows={block.series.map((entry, index) => ({ name: entry.name, value: entry.values[active], index }))}
        />
      ) : null}
      <Legend series={block.series} mark="rect" />
    </div>
  );
}

function HorizontalBars({ block }: { block: Extract<VisualBlock, { type: "bar" }> }) {
  const [ref, width] = useElementWidth<HTMLDivElement>();
  const { active, setActive, onKeyDown, onBlur } = useActiveIndex(block.categories.length);
  const domain = zeroBasedDomain(block.series.flatMap((entry) => entry.values));
  const labelWidth = Math.min(160, Math.max(72, width * 0.28));
  const left = labelWidth + 8;
  const right = 56;
  const x = scaleLinear(domain, left, Math.max(left + 1, width - right));
  const gap = 2;
  const barHeight = block.series.length === 1 ? 16 : Math.max(6, Math.min(14, 40 / block.series.length));
  const groupHeight = barHeight * block.series.length + gap * (block.series.length - 1);
  const rowHeight = groupHeight + 14;
  const height = rowHeight * block.categories.length + 8;

  return (
    <div ref={ref} className="relative">
      {width > 0 ? (
        <svg
          width={width}
          height={height}
          role="img"
          aria-label={`${block.title ?? "Bar chart"}: ${block.categories.length} categories. Use arrow keys to read values.`}
          tabIndex={0}
          onKeyDown={onKeyDown}
          onBlur={onBlur}
          onPointerLeave={() => setActive(null)}
          className="block outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <line x1={x(0)} x2={x(0)} y1={0} y2={height} stroke="var(--muted-foreground)" strokeWidth={1} aria-hidden="true" />
          {block.categories.map((category, categoryIndex) => {
            const rowTop = 4 + rowHeight * categoryIndex;
            const groupTop = rowTop + (rowHeight - groupHeight) / 2;
            return (
              <g key={`${category}-${categoryIndex}`} opacity={active === null || active === categoryIndex ? 1 : 0.55}>
                <text x={labelWidth} y={rowTop + rowHeight / 2} dy="0.32em" textAnchor="end" fontSize={11} fill="var(--foreground)">
                  {category.length > 24 ? `${category.slice(0, 23)}…` : category}
                </text>
                {block.series.map((entry, seriesIndex) => {
                  const value = entry.values[categoryIndex];
                  if (value === null) return null;
                  const top = groupTop + seriesIndex * (barHeight + gap);
                  return (
                    <g key={entry.name}>
                      <path d={barPath("horizontal", x(0), x(value), top, barHeight)} fill={seriesColor(seriesIndex)} />
                      {block.series.length === 1 ? (
                        <text
                          x={x(value) + (value >= 0 ? 6 : -6)}
                          y={top + barHeight / 2}
                          dy="0.32em"
                          textAnchor={value >= 0 ? "start" : "end"}
                          fontSize={10}
                          fill="var(--foreground)"
                          style={{ fontVariantNumeric: "tabular-nums" }}
                        >
                          {formatNumber(value, block.unit)}
                        </text>
                      ) : null}
                    </g>
                  );
                })}
                <rect x={0} y={rowTop} width={width} height={rowHeight} fill="transparent" onPointerEnter={() => setActive(categoryIndex)} />
              </g>
            );
          })}
        </svg>
      ) : (
        <div style={{ height }} />
      )}
      {active !== null && block.series.length > 1 ? (
        <Readout
          label={block.categories[active]}
          unit={block.unit}
          anchor={width}
          containerWidth={width}
          rows={block.series.map((entry, index) => ({ name: entry.name, value: entry.values[active], index }))}
        />
      ) : null}
      <Legend series={block.series} mark="rect" />
    </div>
  );
}

function LineChart({ block }: { block: Extract<VisualBlock, { type: "line" }> }) {
  const [ref, width] = useElementWidth<HTMLDivElement>();
  const { active, setActive, onKeyDown, onBlur } = useActiveIndex(block.x.length);
  const domain = zeroBasedDomain(block.series.flatMap((entry) => entry.values));
  const y = scaleLinear(domain, CHART_HEIGHT - MARGIN.bottom, MARGIN.top);
  const plotRight = Math.max(MARGIN.left + 1, width - MARGIN.right);
  const x = (index: number) => MARGIN.left + ((plotRight - MARGIN.left) * index) / (block.x.length - 1);
  const labels = labelIndices(block.x.length, Math.max(2, Math.floor((plotRight - MARGIN.left) / 72)));
  const xLabel = (index: number) => String(block.x[index]);

  const onPointerMove = (event: React.PointerEvent<SVGSVGElement>) => {
    const bounds = event.currentTarget.getBoundingClientRect();
    const offset = event.clientX - bounds.left - MARGIN.left;
    const step = (plotRight - MARGIN.left) / (block.x.length - 1);
    setActive(Math.min(block.x.length - 1, Math.max(0, Math.round(offset / step))));
  };

  return (
    <div ref={ref} className="relative">
      {width > 0 ? (
        <svg
          width={width}
          height={CHART_HEIGHT}
          role="img"
          aria-label={`${block.title ?? "Line chart"}: ${block.series.length} series over ${block.x.length} points. Use arrow keys to read values.`}
          tabIndex={0}
          onKeyDown={onKeyDown}
          onBlur={onBlur}
          onPointerMove={onPointerMove}
          onPointerLeave={() => setActive(null)}
          className="block outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <YAxis ticks={domain.ticks} y={y} width={width} unit={block.unit} />
          {labels.map((index) => (
            <text
              key={index}
              x={x(index)}
              y={CHART_HEIGHT - MARGIN.bottom + 16}
              textAnchor={index === 0 ? "start" : index === block.x.length - 1 ? "end" : "middle"}
              fontSize={10}
              fill="var(--muted-foreground)"
              aria-hidden="true"
            >
              {xLabel(index)}
            </text>
          ))}
          {block.series.map((entry, seriesIndex) =>
            definedRuns(entry.values).map((run) =>
              // A point with nulls on both sides has no segment to draw.
              run.length === 1 ? (
                <circle
                  key={`${entry.name}-${run[0].index}`}
                  cx={x(run[0].index)}
                  cy={y(run[0].value)}
                  r={3}
                  fill={seriesColor(seriesIndex)}
                />
              ) : (
                <polyline
                  key={`${entry.name}-${run[0].index}`}
                  points={run.map((point) => `${x(point.index)},${y(point.value)}`).join(" ")}
                  fill="none"
                  stroke={seriesColor(seriesIndex)}
                  strokeWidth={2}
                  strokeLinejoin="round"
                  strokeLinecap="round"
                />
              ),
            ),
          )}
          {active !== null ? (
            <line
              x1={x(active)}
              x2={x(active)}
              y1={MARGIN.top}
              y2={CHART_HEIGHT - MARGIN.bottom}
              stroke="var(--muted-foreground)"
              strokeWidth={1}
              aria-hidden="true"
            />
          ) : null}
          {block.series.map((entry, seriesIndex) => {
            const index = active ?? entry.values.length - 1;
            const value = entry.values[index];
            if (value === null || (active === null && block.series.length > 4)) return null;
            return (
              <circle
                key={entry.name}
                cx={x(index)}
                cy={y(value)}
                r={4}
                fill={seriesColor(seriesIndex)}
                stroke="var(--card)"
                strokeWidth={2}
              />
            );
          })}
        </svg>
      ) : (
        <div style={{ height: CHART_HEIGHT }} />
      )}
      {active !== null ? (
        <Readout
          label={xLabel(active)}
          unit={block.unit}
          anchor={x(active)}
          containerWidth={width}
          rows={block.series.map((entry, index) => ({ name: entry.name, value: entry.values[active], index }))}
        />
      ) : null}
      <Legend series={block.series} mark="line" />
    </div>
  );
}

function MetricsBlock({ block }: { block: Extract<VisualBlock, { type: "metrics" }> }) {
  return (
    <section>
      {block.title ? <h4 className="mb-1.5 text-[13px] font-medium text-foreground">{block.title}</h4> : null}
      <dl className="grid grid-cols-[repeat(auto-fit,minmax(140px,1fr))] gap-2">
        {block.items.map((item) => {
          const good = item.delta === undefined || item.delta === 0 ? null : (item.delta > 0) === (item.goodDirection !== "down");
          return (
            <div key={item.label} className="rounded-md border border-border bg-card px-3 py-2">
              <dt className="text-[11px] text-muted-foreground">{item.label}</dt>
              <dd className="m-0 mt-0.5 text-[20px] font-semibold leading-tight text-foreground">
                {isNumberValue(item.value) ? formatNumber(item.value, item.unit) : item.value}
                {isStringValue(item.value) && item.unit ? (
                  <span className="ml-1 text-[12px] font-normal text-muted-foreground">{item.unit}</span>
                ) : null}
              </dd>
              {item.delta !== undefined ? (
                <dd className="m-0 mt-0.5 text-[11px]">
                  <span
                    className="font-medium tabular-nums"
                    style={{ color: good === null ? "var(--muted-foreground)" : good ? "var(--viz-good)" : "var(--viz-bad)" }}
                  >
                    {item.delta > 0 ? "▲ " : item.delta < 0 ? "▼ " : ""}
                    {formatDelta(item.delta, item.unit)}
                  </span>
                  {item.deltaLabel ? <span className="ml-1 text-muted-foreground">{item.deltaLabel}</span> : null}
                </dd>
              ) : null}
            </div>
          );
        })}
      </dl>
    </section>
  );
}

const TIMELINE_STATUS_LABEL = { done: "Done", active: "In progress", pending: "Pending", blocked: "Blocked" } as const;
const TIMELINE_STATUS_MARK = { done: "✓", active: "●", pending: "○", blocked: "!" } as const;

function TimelineBlock({ block }: { block: Extract<VisualBlock, { type: "timeline" }> }) {
  return (
    <section>
      {block.title ? <h4 className="mb-1.5 text-[13px] font-medium text-foreground">{block.title}</h4> : null}
      <div role="list" className="border-l border-border">
        {block.items.map((item, index) => (
          <div role="listitem" key={`${item.date}-${index}`} className="relative py-1.5 pl-5">
            <span
              aria-hidden="true"
              className="absolute -left-[7px] top-[9px] flex h-3.5 w-3.5 items-center justify-center rounded-full border border-border bg-card text-[8px] leading-none"
              style={{ color: item.status ? `var(--viz-status-${item.status})` : "var(--muted-foreground)" }}
            >
              {item.status ? TIMELINE_STATUS_MARK[item.status] : ""}
            </span>
            <div className="flex flex-wrap items-baseline gap-x-2 text-[12px]">
              <span className="tabular-nums text-muted-foreground">{item.date}</span>
              <span className="font-medium text-foreground">{item.label}</span>
              {item.status ? <span className="text-[11px] text-muted-foreground">{TIMELINE_STATUS_LABEL[item.status]}</span> : null}
            </div>
            {item.detail ? <div className="mt-0.5 text-[12px] text-muted-foreground">{item.detail}</div> : null}
          </div>
        ))}
      </div>
    </section>
  );
}

function seriesTable(categories: readonly (string | number)[], series: readonly VisualSeries[], label: string) {
  return {
    head: [label, ...series.map((entry) => entry.name)],
    rows: categories.map((category, index): VisualCell[] => [String(category), ...series.map((entry) => entry.values[index])]),
  };
}

function Block({ block }: { block: VisualBlock }) {
  switch (block.type) {
    case "metrics":
      return <MetricsBlock block={block} />;
    case "timeline":
      return <TimelineBlock block={block} />;
    case "table":
      return (
        <section>
          {block.title ? <h4 className="mb-1.5 text-[13px] font-medium text-foreground">{block.title}</h4> : null}
          <DataTable head={block.columns} rows={block.rows} />
        </section>
      );
    case "bar":
      return (
        <ChartFrame title={block.title} table={seriesTable(block.categories, block.series, "Category")}>
          {block.orientation === "horizontal" ? <HorizontalBars block={block} /> : <VerticalBars block={block} />}
        </ChartFrame>
      );
    case "line":
      return (
        <ChartFrame title={block.title} table={seriesTable(block.x, block.series, "X")}>
          <LineChart block={block} />
        </ChartFrame>
      );
  }
}

export function VisualSpecView({ spec }: { spec: VisualSpec }) {
  return (
    <div className="viz-root not-prose my-3 rounded-lg border border-border bg-card p-3 text-foreground">
      {spec.title ? <h3 className="m-0 mb-2 text-[14px] font-semibold text-foreground">{spec.title}</h3> : null}
      <div className="space-y-4">
        {spec.blocks.map((block, index) => (
          <Block key={index} block={block} />
        ))}
      </div>
      {spec.caption ? <div className="mt-3 text-[11px] text-muted-foreground">{spec.caption}</div> : null}
    </div>
  );
}
