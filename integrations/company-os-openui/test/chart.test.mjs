import test from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Renderer } from "@openuidev/react-lang";
import { library } from "../library.mjs";
import { validateVisual } from "../validate.mjs";
import { formatValue, niceTicks } from "../chart.mjs";

const render = response => renderToStaticMarkup(createElement(Renderer, { response, library, toolProvider: null, publishObservability: false }));
const chart = (kind, points) => `root = Stack([Chart("Turns", "${kind}", [${points.map(([label, value]) => `{label: "${label}", value: ${value}}`).join(", ")}], "Illustrative")])`;

test("values are printed compactly and readably", () => {
  assert.equal(formatValue(1234), "1.2K");
  assert.equal(formatValue(24_000_000), "24M");
  assert.equal(formatValue(0.4567), "0.46");
  assert.equal(formatValue(42), "42");
});

test("axis ticks land on round numbers that cover the data", () => {
  const ticks = niceTicks(0, 87);
  assert.equal(ticks[0], 0);
  assert.ok(ticks[ticks.length - 1] >= 87, "the top tick covers the maximum");
  assert.ok(ticks.every(t => t % 10 === 0 || t % 25 === 0), `ticks are round: ${ticks}`);
});

test("a short bar chart is labeled rows with values, not unlabeled blocks", () => {
  const source = chart("bar", [["Claude Code", 12190000], ["Codex", 9540000], ["OpenCode", 1340000]]);
  validateVisual(source);
  const html = render(source);
  assert.equal((html.match(/class="oui-hbar"/g) ?? []).length, 3, "one row per bar");
  assert.match(html, /Claude Code/);
  assert.match(html, /oui-hbar-value">12.2M</, "each row prints its value");
  assert.doesNotMatch(html, /<svg/, "rows need no canvas");
});

test("a long bar series falls back to columns over a labeled axis", () => {
  const html = render(chart("bar", Array.from({ length: 20 }, (_, i) => [`d${i}`, i * 3])));
  assert.match(html, /<svg/);
  assert.match(html, /class="oui-grid"/, "gridlines are drawn");
  assert.match(html, /class="oui-tick"/, "axis ticks are labeled");
  assert.equal((html.match(/class="oui-col"/g) ?? []).length, 20);
});

test("a line chart has an axis, an area, and its last value labeled", () => {
  const html = render(chart("line", [["Jul", 40], ["Aug", 55], ["Sep", 51]]));
  assert.match(html, /class="oui-area"/);
  assert.match(html, /class="oui-line"/);
  assert.match(html, /class="oui-endvalue"[^>]*>51</, "the latest value is printed");
});

test("negative bars extend left of a zero line", () => {
  const html = render(chart("bar", [["Before", 10], ["Change", -4]]));
  assert.match(html, /oui-hbar-fill is-negative/);
  assert.match(html, /oui-hbar-zero/);
});
