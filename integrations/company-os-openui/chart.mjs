import React from "react";
import { defineComponent } from "@openuidev/react-lang";
import { catalogByName } from "./catalog.mjs";

const h = React.createElement;
const compact = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const MAX_ROW_BARS = 12;

/** Short, readable number: 1,234 -> 1.2K, 0.4567 -> 0.46. */
export function formatValue(value) {
  if (!Number.isFinite(value)) return "—";
  if (Math.abs(value) >= 1000) return compact.format(value);
  if (Number.isInteger(value)) return String(value);
  return String(Math.round(value * 100) / 100);
}

/** About `count` evenly spaced ticks on round numbers covering [lo, hi]. */
export function niceTicks(lo, hi, count = 4) {
  const span = hi - lo || Math.abs(hi) || 1;
  const raw = span / count;
  const magnitude = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map(f => f * magnitude).find(s => s >= raw) ?? raw;
  const start = Math.floor(lo / step) * step;
  const end = Math.ceil(hi / step) * step;
  const ticks = [];
  for (let v = start; v <= end + step / 2; v += step) ticks.push(Math.round(v / step) * step);
  return ticks;
}

/** Horizontal bars: label, bar on a track, value at the bar's end. Negative values extend left of zero. */
function RowBars({ points }) {
  const lo = Math.min(0, ...points.map(p => p.value));
  const hi = Math.max(0, ...points.map(p => p.value));
  const span = hi - lo || 1;
  const zero = ((0 - lo) / span) * 100;
  return h("div", { className: "oui-hbars", role: "list" }, points.map((p, i) => {
    const width = (Math.abs(p.value) / span) * 100;
    const left = p.value >= 0 ? zero : zero - width;
    return h("div", { key: i, className: "oui-hbar", role: "listitem", "aria-label": `${p.label}: ${p.value}` },
      h("span", { className: "oui-hbar-label", title: p.label }, p.label),
      h("span", { className: "oui-hbar-track" },
        lo < 0 ? h("span", { className: "oui-hbar-zero", style: { left: `${zero}%` } }) : null,
        h("span", { className: `oui-hbar-fill${p.value < 0 ? " is-negative" : ""}`, style: { left: `${left}%`, width: `${Math.max(width, 0.6)}%` } })),
      h("span", { className: "oui-hbar-value" }, formatValue(p.value)));
  }));
}

/** Columns or a line over a y axis with gridlines and thinned x labels. */
function AxisChart({ points, kind, title, caption }) {
  const W = 620, H = 240, left = 44, right = 16, top = 16, bottom = 30;
  const ticks = niceTicks(Math.min(0, ...points.map(p => p.value)), Math.max(0, ...points.map(p => p.value)));
  const lo = ticks[0], hi = ticks[ticks.length - 1];
  const plotW = W - left - right, plotH = H - top - bottom;
  const y = v => top + plotH - ((v - lo) / (hi - lo || 1)) * plotH;
  const slot = plotW / points.length;
  const x = i => left + slot * (i + 0.5);
  const every = Math.ceil(points.length / 8);
  const grid = ticks.map(t => h("g", { key: `t${t}` },
    h("line", { x1: left, x2: W - right, y1: y(t), y2: y(t), className: t === 0 ? "oui-axis-zero" : "oui-grid" }),
    h("text", { x: left - 8, y: y(t) + 4, textAnchor: "end", className: "oui-tick" }, formatValue(t))));
  const labels = points.map((p, i) => (i % every === 0
    ? h("text", { key: `l${i}`, x: x(i), y: H - 10, textAnchor: "middle", className: "oui-tick" }, p.label.slice(0, 14))
    : null));
  let marks;
  if (kind === "bar") {
    const bw = Math.min(28, slot * 0.6);
    marks = points.map((p, i) => h("rect", {
      key: i, x: x(i) - bw / 2, y: Math.min(y(p.value), y(0)), width: bw, height: Math.max(1, Math.abs(y(p.value) - y(0))), rx: 3,
      className: p.value < 0 ? "oui-col is-negative" : "oui-col",
    }, h("title", null, `${p.label}: ${p.value}`)));
  } else {
    const path = points.map((p, i) => `${i ? "L" : "M"}${x(i)},${y(p.value)}`).join(" ");
    const area = `${path} L${x(points.length - 1)},${y(lo)} L${x(0)},${y(lo)} Z`;
    const last = points[points.length - 1];
    marks = h("g", null,
      h("path", { d: area, className: "oui-area" }),
      h("path", { d: path, className: "oui-line" }),
      points.length <= 24 ? points.map((p, i) => h("circle", { key: i, cx: x(i), cy: y(p.value), r: 2.5, className: "oui-dot" }, h("title", null, `${p.label}: ${p.value}`))) : null,
      h("text", { x: x(points.length - 1), y: y(last.value) - 8, textAnchor: "end", className: "oui-endvalue" }, formatValue(last.value)));
  }
  return h("svg", { viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": `${title}. ${caption}`, className: "oui-axischart" },
    h("title", null, title), h("desc", null, points.map(p => `${p.label}: ${p.value}`).join("; ")),
    grid, marks, labels);
}

export const Chart = defineComponent({
  ...catalogByName.get("Chart"),
  component: ({ props }) => {
    const { title, kind, caption } = props;
    const points = props.points ?? [];
    const rows = kind === "bar" && points.length <= MAX_ROW_BARS;
    return h("figure", { className: "oui-chart" },
      h("h3", null, title),
      rows ? h(RowBars, { points }) : h(AxisChart, { points, kind, title, caption }),
      h("figcaption", null, caption),
      h("details", null, h("summary", null, "View chart data"),
        h("div", { className: "oui-table-scroll" }, h("table", null,
          h("thead", null, h("tr", null, h("th", { scope: "col" }, "Label"), h("th", { scope: "col" }, "Value"))),
          h("tbody", null, points.map((p, i) => h("tr", { key: i }, h("td", null, p.label), h("td", null, String(p.value)))))))));
  },
});

export const chartStyle = `.oui-chart{display:grid;gap:10px}.oui-chart h3{margin-bottom:2px}.oui-hbars{display:grid;gap:6px}.oui-hbar{display:grid;grid-template-columns:minmax(80px,28%) 1fr auto;align-items:center;gap:12px;font-size:13px}.oui-hbar-label{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--zeron-text)}.oui-hbar-track{position:relative;height:14px;border-radius:4px;background:color-mix(in srgb,var(--zeron-border) 45%,transparent)}.oui-hbar-fill{position:absolute;top:0;bottom:0;border-radius:4px;background:var(--zeron-accent)}.oui-hbar-fill.is-negative{background:#eb7a7a}.oui-hbar-zero{position:absolute;top:-3px;bottom:-3px;width:1px;background:var(--zeron-muted)}.oui-hbar-value{min-width:48px;text-align:right;font-variant-numeric:tabular-nums;font-weight:600}.oui-chart .oui-axischart{max-height:260px}.oui-grid{stroke:var(--zeron-border);stroke-width:1;stroke-dasharray:2 4}.oui-axis-zero{stroke:var(--zeron-muted);stroke-width:1}.oui-tick{fill:var(--zeron-muted);font-size:11px;font-variant-numeric:tabular-nums}.oui-col{fill:var(--zeron-accent)}.oui-col.is-negative{fill:#eb7a7a}.oui-line{fill:none;stroke:var(--zeron-accent);stroke-width:2.5;stroke-linejoin:round;stroke-linecap:round}.oui-area{fill:var(--zeron-accent);opacity:.14}.oui-dot{fill:var(--zeron-bg);stroke:var(--zeron-accent);stroke-width:2}.oui-endvalue{fill:var(--zeron-text);font-size:12px;font-weight:600}.oui-chart figcaption{font-size:12px;color:var(--zeron-muted)}`;
