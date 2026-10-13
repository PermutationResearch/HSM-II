import test from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Renderer } from "@openuidev/react-lang";
import { library } from "../library.mjs";
import { validateVisual } from "../validate.mjs";

export const fixture = 'root = Stack([Card("Quarterly revenue", [Metric("Total", "$120k", "Illustrative data"), Chart("Revenue", "bar", [{label: "Q1", value: 20}, {label: "Q2", value: 100}], "Illustrative data; USD thousands"), Table(["Quarter", "Revenue"], [["Q1", "$20k"], ["Q2", "$100k"]])])])';

test("real OpenUI parser admits the shared card, chart, metric and table fixture", () => {
  const parsed = validateVisual(fixture);
  assert.equal(parsed.root.typeName, "Stack");
  const html = renderToStaticMarkup(createElement(Renderer, { response: fixture, library, toolProvider: null, publishObservability: false }));
  assert.match(html, /Quarterly revenue/);
  assert.match(html, /oui-hbar-value">20</, "each bar shows its value");
  assert.match(html, /oui-hbar-value">100</);
  assert.match(html, /View chart data/);
  assert.match(html, /\$120k/);
});

test("untrusted text stays inert rather than creating HTML or resource requests", () => {
  const response = 'root = Stack([Text("<img src=https://attacker.invalid/pixel onerror=alert(1)>")])';
  validateVisual(response);
  const html = renderToStaticMarkup(createElement(Renderer, { response, library, publishObservability: false }));
  assert.doesNotMatch(html, /<img|<script|<a\b/);
  assert.match(html, /&lt;img/);
});

test("unknown components, malformed tables, non-finite and oversized data are rejected", () => {
  for (const response of [
    'root = Stack([Button("Approve")])',
    'root = Stack([Table(["One"], [["1", "2"]])])',
    'root = Stack([Chart("Bad", "bar", [{label:"A",value:1e999}], "Source")])',
    'root = Stack([Text("' + "x".repeat(8001) + '")])',
    'root = Stack([Chart("Bad", "bar", [], "Source")])',
  ]) assert.throws(() => validateVisual(response), undefined, response.slice(0, 100));
  assert.throws(() => validateVisual("x".repeat(256 * 1024 + 1)), /256 KiB/);
});

test("unresolved or incomplete final replies are not accepted as completed visuals", () => {
  assert.throws(() => validateVisual('root = Stack([missing])'), /incomplete/);
  assert.throws(() => validateVisual('root = Stack([Text("hello'), /incomplete/);
});

test("streamed partial components render incrementally while missing required arguments remain pending", () => {
  const partial = 'root = Stack([Text("Measured';
  assert.equal(validateVisual(partial, true).root.props.children[0].props.text, "Measured");
  assert.doesNotThrow(() => validateVisual('root = Stack([Chart("Revenue", "bar", [{label:"Q1", value:2}', true));
  assert.throws(() => validateVisual('root = Stack([Button("Approve")])', true));
});

test("deeply nested visuals are rejected before React rendering", () => {
  const response = 'root = ' + 'Stack(['.repeat(26) + 'Text("end")' + '])'.repeat(26);
  assert.throws(() => validateVisual(response), /complex/);
});

test("hidden queries, mutations and state are refused even when the displayed root is valid", () => {
  for (const declaration of ['q = Query("delete_task", {})', 'm = Mutation("approve_request", {})', '$value = "changed"']) {
    assert.throws(() => validateVisual(`${declaration}\nroot = Stack([Text("Looks harmless")])`), /read-only/);
  }
});
