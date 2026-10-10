import React from "react";
import { Form, GroundedRecord } from "./forms.mjs";
import { PricingCalculator } from "./pricing.mjs";
import { createLibrary, defineComponent } from "@openuidev/react-lang";
import { catalogByName } from "./catalog.mjs";

const h = React.createElement;
const define = (name, component) => defineComponent({ ...catalogByName.get(name), component });

const Stack = define("Stack", ({ props, renderNode }) => h("div", { className: "oui-stack" }, props.children.map((child, i) => h(React.Fragment, { key: i }, renderNode(child)))));
const Row = define("Row", ({ props, renderNode }) => h("div", { className: "oui-row" }, props.children.map((child, i) => h("div", { key: i }, renderNode(child)))));
const Text = define("Text", ({ props }) => h("p", { className: "oui-text" }, props.text));
const Card = define("Card", ({ props, renderNode }) => h("section", { className: "oui-card" }, h("h3", null, props.title), props.children.map((child, i) => h(React.Fragment, { key: i }, renderNode(child)))));
const Metric = define("Metric", ({ props }) => h("dl", { className: "oui-metric" }, h("dt", null, props.label), h("dd", null, props.value), h("p", null, props.detail)));
const Table = define("Table", ({ props }) => {
  const header = h("thead", null, h("tr", null, props.columns.map((cell, i) => h("th", { key: i, scope: "col" }, cell))));
  const body = h("tbody", null, props.rows.map((row, i) => h("tr", { key: i }, row.map((cell, j) => h("td", { key: j }, cell)))));
  return h("div", { className: "oui-table-scroll" }, h("table", null, header, body));
});

const Chart = define("Chart", ({ props }) => {
  const { points, title, kind, caption } = props;
  const lo = Math.min(0, ...points.map(p => p.value));
  const hi = Math.max(0, ...points.map(p => p.value));
  const range = hi - lo || 1;
  const y = value => 200 - (value - lo) / range * 175;
  const width = 560 / points.length;
  const baseline = y(0);
  const marks = kind === "bar"
    ? points.map((p, i) => h("rect", { key: i, x: 30 + width * i + width * 0.15, y: Math.min(y(p.value), baseline), width: width * 0.7, height: Math.max(1, Math.abs(y(p.value) - baseline)), fill: "var(--zeron-accent)" }, h("title", null, `${p.label}: ${p.value}`)))
    : h("g", null,
      h("polyline", { points: points.map((p, i) => `${30 + width * (i + 0.5)},${y(p.value)}`).join(" "), fill: "none", stroke: "var(--zeron-accent)", strokeWidth: 3 }),
      points.map((p, i) => h("circle", { key: i, cx: 30 + width * (i + 0.5), cy: y(p.value), r: 3, fill: "var(--zeron-accent)" }, h("title", null, `${p.label}: ${p.value}`))));
  return h("figure", { className: "oui-chart" }, h("h3", null, title),
    h("svg", { viewBox: "0 0 620 235", role: "img", "aria-label": `${title}. ${caption}` },
      h("title", null, title), h("desc", null, points.map(p => `${p.label}: ${p.value}`).join("; ")),
      h("line", { x1: 30, x2: 590, y1: baseline, y2: baseline, stroke: "var(--zeron-border)" }),
      marks,
      points.filter((_, i) => points.length <= 8 || i % Math.ceil(points.length / 8) === 0).map(p => h("text", { key: points.indexOf(p), x: 30 + width * (points.indexOf(p) + 0.5), y: 224, textAnchor: "middle", fill: "var(--zeron-muted)", fontSize: 11 }, p.label.slice(0, 16)))),
    h("figcaption", null, caption),
    h("details", null, h("summary", null, "View chart data"), h(Table.component, { props: { columns: ["Label", "Value"], rows: points.map(p => [p.label, String(p.value)]) } })));
});

export const components = [Stack, Row, Text, Card, Metric, Table, Chart, PricingCalculator, Form, GroundedRecord];
export const library = createLibrary({ components, root: "Stack" });
export { libraryVersion } from "./catalog.mjs";
export const style = `
:root{--zeron-bg:#101113;--zeron-surface:#181a1e;--zeron-text:#e1e3e6;--zeron-muted:#a3a8b2;--zeron-border:#383d46;--zeron-accent:#7ab8ff;color-scheme:dark}
*{box-sizing:border-box}body{margin:0;background:var(--zeron-bg);color:var(--zeron-text);font:14px/1.55 system-ui,sans-serif}h3,p,dl,dd,figure{margin:0}h3{font-size:15px;font-weight:600;margin-bottom:10px}.oui-stack,.oui-card{display:grid;gap:12px}.oui-row{display:flex;flex-wrap:wrap;gap:16px}.oui-row>div{flex:1 1 180px;min-width:0}.oui-card{padding:16px;border:1px solid var(--zeron-border);border-radius:8px;background:var(--zeron-surface)}.oui-text{white-space:pre-wrap;overflow-wrap:anywhere}.oui-metric dt,figcaption{color:var(--zeron-muted);font-size:12px}.oui-metric dd{font-size:28px;font-weight:600;font-variant-numeric:tabular-nums}.oui-metric p{font-size:12px;color:var(--zeron-muted)}.oui-table-scroll{overflow:auto;max-width:100%}table{width:100%;border-collapse:collapse;font-size:12px}th,td{padding:8px 10px;border-bottom:1px solid var(--zeron-border);text-align:left;overflow-wrap:anywhere}th{font-weight:600}svg{display:block;width:100%;max-height:320px}.oui-chart details{margin-top:8px;font-size:12px}summary{cursor:pointer;color:var(--zeron-muted)}.oui-error{border:1px solid var(--zeron-border);padding:12px;color:var(--zeron-muted)}pre{white-space:pre-wrap;overflow-wrap:anywhere;font-size:11px}
`;
