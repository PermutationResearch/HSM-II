import React from "react";
import { Form, GroundedRecord } from "./forms.mjs";
import { PricingCalculator } from "./pricing.mjs";
import { FormulaTool } from "./interactive-formula.mjs";
import { RouteExplorer } from "./interactive-route.mjs";
import { SpatialExplorer } from "./interactive-spatial.mjs";
import { Pipeline, pipelineStyle } from "./pipeline.mjs";
import { MemoryTree, memoryTreeStyle } from "./memory-tree.mjs";
import { Chart, chartStyle } from "./chart.mjs";
import { Figure, Checklist, figureStyle } from "./figure.mjs";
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

export const components = [Stack, Row, Text, Card, Metric, Table, Chart, PricingCalculator, FormulaTool, RouteExplorer, SpatialExplorer, Pipeline, MemoryTree, Figure, Checklist, Form, GroundedRecord];
export const library = createLibrary({ components, root: "Stack" });
export { libraryVersion } from "./catalog.mjs";
export const style = `
:root{--zeron-bg:#101113;--zeron-surface:#181a1e;--zeron-text:#e1e3e6;--zeron-muted:#a3a8b2;--zeron-border:#383d46;--zeron-accent:#7ab8ff;color-scheme:dark}
*{box-sizing:border-box}body{margin:0;background:var(--zeron-bg);color:var(--zeron-text);font:14px/1.55 system-ui,sans-serif}h3,p,dl,dd,figure{margin:0}h3{font-size:15px;font-weight:600;margin-bottom:10px}.oui-stack,.oui-card{display:grid;gap:12px}.oui-row{display:flex;flex-wrap:wrap;gap:16px}.oui-row>div{flex:1 1 180px;min-width:0}.oui-card{padding:16px;border:1px solid var(--zeron-border);border-radius:8px;background:var(--zeron-surface)}.oui-text{white-space:pre-wrap;overflow-wrap:anywhere}.oui-metric dt,figcaption{color:var(--zeron-muted);font-size:12px}.oui-metric dd{font-size:28px;font-weight:600;font-variant-numeric:tabular-nums}.oui-metric p{font-size:12px;color:var(--zeron-muted)}.oui-table-scroll{overflow:auto;max-width:100%}table{width:100%;border-collapse:collapse;font-size:12px}th,td{padding:8px 10px;border-bottom:1px solid var(--zeron-border);text-align:left;overflow-wrap:anywhere}th{font-weight:600}svg{display:block;width:100%;max-height:320px}.oui-chart details{margin-top:8px;font-size:12px}summary{cursor:pointer;color:var(--zeron-muted)}.oui-error{border:1px solid var(--zeron-border);padding:12px;color:var(--zeron-muted)}pre{white-space:pre-wrap;overflow-wrap:anywhere;font-size:11px}
.oui-caption,.oui-coordinates{font-size:12px;color:var(--zeron-muted)}.oui-card button,.oui-card input{font:inherit}.oui-card button{cursor:pointer;border:1px solid var(--zeron-border);border-radius:7px;padding:5px 9px;color:var(--zeron-text);background:var(--zeron-bg)}.oui-card button:focus-visible,.oui-card input:focus-visible{outline:2px solid var(--zeron-accent);outline-offset:2px}.oui-tool-inputs,.oui-tool-results{display:grid;grid-template-columns:repeat(auto-fit,minmax(150px,1fr));gap:12px}.oui-tool-inputs label,.oui-spatial-controls label{display:block;font-size:12px}.oui-tool-inputs input,.oui-spatial-controls input{width:100%;accent-color:var(--zeron-accent)}.oui-tool-results{margin:8px 0}.oui-tool-results dd{font-size:20px;font-weight:600}.oui-route-map{position:relative;min-height:220px;aspect-ratio:16/9;overflow:hidden;border:1px solid var(--zeron-border);border-radius:8px;background:linear-gradient(135deg,transparent 40%,#253344 40%,#253344 42%,transparent 42%),repeating-linear-gradient(0deg,transparent 0 23px,var(--zeron-border) 24px),repeating-linear-gradient(90deg,transparent 0 23px,var(--zeron-border) 24px),var(--zeron-bg)}.oui-route-map svg{position:absolute;inset:0;width:100%;height:100%;max-height:none}.oui-route-map .oui-route-pin{position:absolute;transform:translate(-50%,-50%);min-width:28px;min-height:28px;padding:3px;border-radius:50%;font-size:12px;font-weight:700;background:var(--zeron-surface)}.oui-route-map .oui-route-pin.is-active{background:var(--zeron-accent);color:#101113}.oui-route-filters{display:flex;gap:6px;flex-wrap:wrap}.oui-route-filters button[aria-pressed=true]{border-color:var(--zeron-accent)}.oui-route-content{display:grid;grid-template-columns:minmax(120px,1fr) minmax(180px,2fr);gap:12px}.oui-route-list{margin:0;padding-left:20px;max-height:200px;overflow:auto}.oui-route-list li{margin:0 0 6px}.oui-route-list button{width:100%;text-align:left}.oui-route-list button[aria-current=true]{border-color:var(--zeron-accent)}.oui-route-detail{display:grid;align-content:start;gap:6px}.oui-route-detail h4{margin:0}.oui-route-detail button{justify-self:start}.oui-spatial svg{min-height:240px;border:1px solid var(--zeron-border);border-radius:8px;background:radial-gradient(circle at center,#263142,var(--zeron-bg) 70%)}.oui-spatial-controls{display:grid;grid-template-columns:1fr 1fr auto;align-items:end;gap:10px}@media(max-width:480px){.oui-route-content,.oui-spatial-controls{grid-template-columns:1fr}}
${pipelineStyle}
${memoryTreeStyle}
${chartStyle}
${figureStyle}
`;
