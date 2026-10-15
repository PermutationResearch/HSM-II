import React from "react";
import { defineComponent } from "@openuidev/react-lang";
import { catalogByName } from "./catalog.mjs";
import { orderPipeline, routePipelineEdges } from "./pipeline-layout.mjs";

const h = React.createElement;
const ROW = 36;
const LANE_GAP = 9;
const STATE_LABEL = { pending: "Pending", waiting: "Waiting", running: "Running", ok: "Ok", failed: "Failed", skipped: "Skipped" };

function formatSeconds(value) {
  if (!Number.isFinite(value)) return "—";
  if (value < 60) return `${Math.round(value * 10) / 10}s`;
  return `${Math.floor(value / 60)}m ${Math.round(value % 60)}s`;
}

/** The gutter widens with the number of lanes so a skip edge is never clipped. */
function gutterWidth(lanes) {
  return 30 + lanes * LANE_GAP;
}

function Gutter({ rows, routes, width }) {
  const nodeX = width - 12;
  const y = index => index * ROW + ROW / 2;
  const laneX = lane => nodeX - 12 - lane * LANE_GAP;
  const described = routes.map(route => `${rows[route.from].step.label} → ${rows[route.to].step.label}`).join("; ");
  return h("svg", {
    className: "oui-pipeline-gutter",
    viewBox: `0 0 ${width} ${rows.length * ROW}`,
    width,
    height: rows.length * ROW,
    role: "img",
    "aria-label": described ? `Dependencies: ${described}` : "No dependencies",
  },
  h("defs", null, h("marker", { id: "oui-pipeline-arrow", viewBox: "0 0 6 6", refX: 5, refY: 3, markerWidth: 6, markerHeight: 6, orient: "auto" },
    h("path", { d: "M0,0 L6,3 L0,6 z", fill: "var(--zeron-muted)" }))),
  routes.map((route, i) => {
    const d = route.lane === null
      ? `M${nodeX},${y(route.from) + 6} V${y(route.to) - 6}`
      : `M${nodeX - 6},${y(route.from)} H${laneX(route.lane)} V${y(route.to)} H${nodeX - 7}`;
    return h("path", { key: i, d, fill: "none", stroke: "var(--zeron-muted)", strokeWidth: 1.4, markerEnd: "url(#oui-pipeline-arrow)" });
  }),
  rows.map((row, i) => h("circle", { key: row.step.id, cx: nodeX, cy: y(i), r: 5.5, className: `oui-pipeline-node is-${row.step.state}` })));
}

function Timeline({ step, end }) {
  if (!Number.isFinite(step.startSeconds) || !Number.isFinite(step.durationSeconds) || end <= 0) {
    return h("div", { className: "oui-pipeline-track" });
  }
  const left = (step.startSeconds / end) * 100;
  const width = Math.max(1, (step.durationSeconds / end) * 100);
  return h("div", { className: "oui-pipeline-track" },
    h("span", { className: `oui-pipeline-bar is-${step.state}`, style: { left: `${left}%`, width: `${Math.min(width, 100 - left)}%` } }));
}

export const Pipeline = defineComponent({
  ...catalogByName.get("Pipeline"),
  component: ({ props }) => {
    const steps = props.steps ?? [];
    const edges = props.edges ?? [];
    // A streamed partial may not be a complete DAG yet; fall back to source order.
    const rows = orderPipeline(steps, edges) ?? steps.map(step => ({ step, depth: 0 }));
    const routes = routePipelineEdges(rows, edges);
    const lanes = routes.reduce((max, route) => (route.lane === null ? max : Math.max(max, route.lane + 1)), 0);
    const width = gutterWidth(lanes);
    const end = Math.max(0, ...steps.map(step => (step.startSeconds ?? 0) + (step.durationSeconds ?? 0)));
    const header = h("div", { className: "oui-pipeline-row is-header", role: "row" },
      h("span", { role: "columnheader" }, ""),
      h("span", { role: "columnheader" }, "Step"),
      h("span", { role: "columnheader" }, "State"),
      h("span", { role: "columnheader" }, "Progress"),
      h("span", { role: "columnheader" }, end > 0 ? `0s – ${formatSeconds(end)}` : "Timeline"),
      h("span", { role: "columnheader" }, "Span"));
    const body = h("div", { className: "oui-pipeline-body", style: { height: rows.length * ROW } },
      h(Gutter, { rows, routes, width }),
      rows.map(({ step }) => h("div", { key: step.id, className: "oui-pipeline-row", role: "row", style: { height: ROW } },
        h("span", { role: "cell", "aria-hidden": true }),
        h("span", { role: "cell", className: "oui-pipeline-step" },
          step.branch ? h("span", { className: "oui-pipeline-branch" }, step.branch) : null,
          h("span", { className: "oui-pipeline-label" }, step.label)),
        h("span", { role: "cell", className: `oui-pipeline-state is-${step.state}` }, STATE_LABEL[step.state] ?? step.state),
        h("span", { role: "cell", className: "oui-pipeline-progress" },
          step.detail ?? (Number.isFinite(step.progress) ? `${Math.round(step.progress * 100)}%` : "—"),
          Number.isFinite(step.progress) ? h("span", { className: "oui-pipeline-meter" }, h("span", { style: { width: `${step.progress * 100}%` } })) : null),
        h("span", { role: "cell" }, h(Timeline, { step, end })),
        h("span", { role: "cell", className: "oui-pipeline-span" }, Number.isFinite(step.durationSeconds) ? formatSeconds(step.durationSeconds) : "—"))));
    return h("figure", { className: "oui-card oui-pipeline", style: { "--oui-pipeline-gutter": `${width}px` } },
      h("h3", null, props.title),
      h("div", { className: "oui-table-scroll" }, h("div", { role: "table", "aria-label": props.title, className: "oui-pipeline-table" }, header, body)),
      h("figcaption", null, props.caption));
  },
});

export const pipelineStyle = `.oui-pipeline-table{min-width:560px}.oui-pipeline-row{display:grid;grid-template-columns:var(--oui-pipeline-gutter,30px) minmax(140px,2fr) 84px 92px minmax(120px,2fr) 56px;align-items:center;gap:8px;font-size:12px;border-bottom:1px solid var(--zeron-border)}.oui-pipeline-row.is-header{height:28px;color:var(--zeron-muted);font-size:11px}.oui-pipeline-body{position:relative}.oui-pipeline .oui-pipeline-gutter{position:absolute;left:0;top:0;width:var(--oui-pipeline-gutter,30px);max-height:none;pointer-events:none}.oui-pipeline-step{display:flex;gap:6px;min-width:0;align-items:baseline}.oui-pipeline-label{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.oui-pipeline-branch{color:var(--zeron-muted);font-size:11px}.oui-pipeline-state::before{content:"";display:inline-block;width:7px;height:7px;border-radius:50%;margin-right:6px;background:currentColor}.oui-pipeline-progress{display:grid;gap:3px;font-variant-numeric:tabular-nums;color:var(--zeron-muted)}.oui-pipeline-meter{display:block;height:3px;background:var(--zeron-border);border-radius:2px}.oui-pipeline-meter span{display:block;height:3px;background:var(--zeron-accent);border-radius:2px}.oui-pipeline-track{position:relative;height:10px;background:linear-gradient(90deg,var(--zeron-border) 1px,transparent 1px) 0 0/25% 100%}.oui-pipeline-bar{position:absolute;top:2px;height:6px;border-radius:3px;background:var(--zeron-muted)}.oui-pipeline-span{text-align:right;font-variant-numeric:tabular-nums;color:var(--zeron-muted)}.oui-pipeline-state.is-ok{color:#6fcf97}.oui-pipeline-state.is-running{color:var(--zeron-accent)}.oui-pipeline-state.is-failed{color:#eb7a7a}.oui-pipeline-state.is-pending,.oui-pipeline-state.is-waiting,.oui-pipeline-state.is-skipped{color:var(--zeron-muted)}.oui-pipeline-bar.is-ok{background:#6fcf97}.oui-pipeline-bar.is-running{background:var(--zeron-accent)}.oui-pipeline-bar.is-failed{background:#eb7a7a}.oui-pipeline-node{fill:var(--zeron-bg);stroke:var(--zeron-muted);stroke-width:1.4}.oui-pipeline-node.is-ok{fill:#6fcf97;stroke:#6fcf97}.oui-pipeline-node.is-running{fill:var(--zeron-accent);stroke:var(--zeron-accent)}.oui-pipeline-node.is-failed{fill:#eb7a7a;stroke:#eb7a7a}`;
