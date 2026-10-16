import test from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Renderer } from "@openuidev/react-lang";
import { library } from "../library.mjs";
import { validateVisual } from "../validate.mjs";
import { apportion, sankeyLayout, squarify, waterfallSteps } from "../figure-layout.mjs";

const render = response => renderToStaticMarkup(createElement(Renderer, { response, library, toolProvider: null, publishObservability: false }));
const q = value => JSON.stringify(value);
const series = list => `[${list.map(([name, values]) => `{name: ${q(name)}, values: [${values.join(", ")}]}`).join(", ")}]`;
const figure = (kind, labels, seriesList, extra = "") => `root = Stack([Figure("Fig", "${kind}", [${labels.map(q).join(", ")}], ${series(seriesList)}, "Illustrative"${extra})])`;
const months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun"];

test("treemap tiles exactly the area it is given", () => {
  const rects = squarify([18, 16, 13, 13, 12, 11, 6, 5, 4, 2], 0, 0, 640, 380);
  const area = rects.reduce((sum, r) => sum + r.w * r.h, 0);
  assert.ok(Math.abs(area - 640 * 380) < 1e-6, `tiles cover the box (${area})`);
  assert.ok(rects.every(r => r.x >= -1e-9 && r.y >= -1e-9 && r.x + r.w <= 640 + 1e-6 && r.y + r.h <= 380 + 1e-6), "no tile leaves the box");
  // Squarify keeps every tile that matters near square; only a sliver of the tail may stretch.
  const big = rects.filter(r => r.w * r.h >= 0.05 * 640 * 380).map(r => Math.max(r.w / r.h, r.h / r.w));
  assert.ok(Math.max(...big) < 3, `tiles holding 5%+ stay near square (worst ${Math.max(...big).toFixed(2)})`);
});

test("waffle shares always add up to exactly 100 cells", () => {
  assert.deepEqual(apportion([40, 39, 21]), [40, 39, 21]);
  const counts = apportion([1, 1, 1]);
  assert.equal(counts.reduce((a, b) => a + b, 0), 100);
  assert.ok(Math.max(...counts) - Math.min(...counts) <= 1, "equal shares differ by at most one cell");
});

test("waterfall carries a running total from start to end", () => {
  const steps = waterfallSteps([132, -35, 9.7, -9.4, 29, -8.8]);
  assert.equal(steps[0].kind, "total");
  assert.equal(steps.at(-1).kind, "total");
  assert.ok(Math.abs(steps.at(-1).value - 117.5) < 1e-9, "end total is start plus every change");
  assert.deepEqual(steps.slice(1, -1).map(s => s.kind), ["down", "up", "down", "up", "down"]);
  assert.ok(steps.slice(1, -1).every((s, i) => Math.abs(s.from - steps[i].to) < 1e-9), "each step starts where the last ended");
});

test("sankey bands conserve each node's flow", () => {
  const links = [{ from: 0, to: 3, value: 18 }, { from: 1, to: 3, value: 8 }, { from: 1, to: 4, value: 30 }, { from: 1, to: 5, value: 20 }, { from: 2, to: 5, value: 23 }];
  const { nodes, links: bands } = sankeyLayout(6, links, { top: 0, height: 300, gap: 20 });
  assert.deepEqual(nodes.map(n => n.side), ["left", "left", "left", "right", "right", "right"]);
  for (const node of nodes) {
    const sent = bands.filter(b => b.from === node.i).reduce((s, b) => s + b.h0, 0);
    const taken = bands.filter(b => b.to === node.i).reduce((s, b) => s + b.h1, 0);
    assert.ok(Math.abs(Math.max(sent, taken) - node.h) < 1e-6, `node ${node.i} bands fill its height`);
    const outgoing = bands.filter(b => b.from === node.i).sort((a, b) => a.y0 - b.y0);
    outgoing.forEach((band, k) => {
      const expected = k ? outgoing[k - 1].y0 + outgoing[k - 1].h0 : node.y;
      assert.ok(Math.abs(band.y0 - expected) < 1e-6, `node ${node.i} bands stack edge to edge without overlap`);
    });
  }
});

test("every kind renders its essentials", () => {
  const cases = [
    [figure("columns", ["that", "this", "ok"], [["count", [92, 59, 49]]], `, {label: "avg", value: 41}`), /avg 41/],
    [figure("lollipop", ["sure", "lore", "ok"], [["score", [98, 66, 12]]]), /oui-fig-stem is-top/],
    [figure("waterfall", ["start", "fine", "hmm", "end"], [["delta", [132, -35, 9.7]]]), /\+9\.7/],
    [figure("treemap", ["stuff", "sure", "other"], [["share", [18, 16, 13]]]), /stuff/],
    [figure("waffle", ["ok", "sure", "this"], [["share", [40, 39, 21]]]), />40%</],
    [figure("heatmap", ["W17", "W18"], [["Mon", [3, 5]], ["Tue", [0, 2]]]), /less/],
    [figure("gauge", [], [["morale", [15]]], `, null, null, 0, 100, [{label: "meh", to: 40}, {label: "fine", to: 85}, {label: "a lot", to: 100}]`), /morale/],
    [figure("radar", ["luck", "aura", "chaos", "speed", "vibes"], [["now", [9, 8, 9, 4, 6]], ["before", [7, 4, 9, 5, 5]]]), /oui-fig-area/],
    [figure("bump", ["R1", "R2", "R3"], [["hmm", [1, 2, 1]], ["this", [2, 1, 2]]]), /#2/],
    [figure("stacked", ["Claude Code", "Codex"], [["low", [5, 11]], ["high", [55, 39]]]), /oui-fig-stackrow/],
    [`root = Stack([Figure("Fig", "sankey", ["stuff", "maybe", "that", "no"], [], "Illustrative", null, [{from: 0, to: 3, value: 18}, {from: 1, to: 2, value: 15}, {from: 1, to: 3, value: 24}])])`, /oui-fig-flow/],
    [figure("ridgeline", ["0", "50", "100"], [["Jan", [0, 4, 1]], ["Feb", [1, 3, 0]]]), /oui-fig-ridge/],
    [figure("rose", months, [["value", [3, 5, 7, 8, 9, 6]]]), /May/],
    [figure("lines", months, [["Claude Code", [1, 3, 6, 7, 5, 3]], ["Codex", [0, 2, 5, 6, 6, 4]]]), /Codex 4/],
  ];
  for (const [source, expected] of cases) {
    assert.doesNotThrow(() => validateVisual(source), source.slice(0, 90));
    assert.match(render(source), expected, source.slice(0, 90));
  }
});

test("each kind refuses data it cannot draw honestly", () => {
  for (const [label, source] of [
    ["series length mismatch", figure("columns", ["a", "b"], [["s", [1]]])],
    ["negative treemap share", figure("treemap", ["a", "b"], [["s", [3, -1]]])],
    ["waterfall labels must add an end label", figure("waterfall", ["start", "x"], [["d", [10, 2]]])],
    ["bump ranks out of range", figure("bump", ["R1"], [["a", [3]], ["b", [1]]])],
    ["radar with two axes", figure("radar", ["a", "b"], [["s", [1, 2]]])],
    ["gauge bands out of order", figure("gauge", [], [["g", [5]]], `, null, null, 0, 100, [{label: "hi", to: 80}, {label: "lo", to: 20}]`)],
    ["sankey link to a missing node", `root = Stack([Figure("F", "sankey", ["a", "b"], [], "c", null, [{from: 0, to: 7, value: 1}])])`],
    ["two series for a single-series kind", figure("waffle", ["a"], [["s", [1]], ["t", [1]]])],
  ]) assert.throws(() => validateVisual(source), undefined, label);
});

test("the comparison kinds render their essentials", () => {
  const cases = [
    [figure("paired", ["p50", "p99"], [["before", [120, 410]], ["after", [95, 380]]]), /-25/],
    [figure("diverging", ["a", "b"], [["delta", [12, -8]]]), /\+12/],
    [figure("scatter", ["Gemini", "Grok", "Kimi"], [["p50", [120, 95, 210]], ["cost", [0.3, 0.2, 0.6]]]), /Kimi/],
    [figure("change", ["Wall time", "Build units"], [["0.7.0", [468, 935]], ["0.7.1", [314, 40]]]), /23\.4× less/],
    [figure("multiples", ["Mon", "Tue", "Wed"], [["Latency", [120, 95, 210]], ["Cost", [0.3, 0.2, 0.6]]]), /oui-fig-multiple/],
    [figure("progress", ["Tests", "Lint"], [["score", [12, 7]]], `, null, null, null, 12`), /12\/12/],
    [figure("area", ["Jul", "Aug", "Sep"], [["Sol", [50, 40, 2]], ["Opus 5.5", [0, 0, 51]], ["Other", [50, 60, 47]]]), /Opus 5\.5 51%/],
    [figure("donut", ["ok", "sure", "this"], [["share", [40, 39, 21]]]), />40%</],
  ];
  for (const [source, expected] of cases) {
    assert.doesNotThrow(() => validateVisual(source), source.slice(0, 90));
    assert.match(render(source), expected, source.slice(0, 90));
  }
  for (const [label, source] of [
    ["change needs positive values", figure("change", ["a"], [["before", [0]], ["after", [3]]])],
    ["scatter needs exactly x and y", figure("scatter", ["a"], [["x", [1]]])],
    ["progress cannot exceed max", figure("progress", ["a"], [["s", [13]]], `, null, null, null, 12`)],
    ["multiples needs two series", figure("multiples", ["a"], [["s", [1]]])],
  ]) assert.throws(() => validateVisual(source), undefined, label);
});

test("a checklist shows overall and per-group progress with struck-through done items", () => {
  const source = `root = Stack([Checklist("Todo", [{title: "Branch consolidation", items: [{text: "Verify build", state: "done"}, {text: "Merge lineages", state: "active"}, {text: "Delete losers", state: "todo"}]}])])`;
  validateVisual(source);
  const html = render(source);
  assert.match(html, /1\/3/);
  assert.match(html, /class="is-done"/);
  assert.match(html, /oui-check is-active/);
});
