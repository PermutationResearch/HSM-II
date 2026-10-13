import test from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Renderer } from "@openuidev/react-lang";
import { library } from "../library.mjs";
import { validateVisual } from "../validate.mjs";
import { orderPipeline, routePipelineEdges } from "../pipeline-layout.mjs";

const step = (id, label, state, extra = "") => `{id: "${id}", label: "${label}", state: "${state}"${extra}}`;
const edge = (from, to) => `{from: "${from}", to: "${to}"}`;

// The nightly_orders run: a fan-out, a join, and an ok/mismatch branch that rejoins.
export const pipelineFixture = `root = Stack([Pipeline("nightly_orders", [${[
  step("summary", "Record summary", "pending"),
  step("pull", "Pull orders", "ok", ', detail: "1K/1K", progress: 1, startSeconds: 0, durationSeconds: 8'),
  step("prepare", "Prepare orders", "ok"),
  step("dims", "daily_dims", "ok", ", startSeconds: 9, durationSeconds: 7"),
  step("wait", "Wait for inputs", "ok", ", startSeconds: 15, durationSeconds: 3"),
  step("load", "Load regions", "running", ', detail: "0/3", progress: 0, startSeconds: 18, durationSeconds: 3'),
  step("counts", "Counts match?", "pending"),
  step("promote", "Promote to prod", "pending", ', branch: "ok"'),
  step("quarantine", "Quarantine", "pending", ', branch: "mismatch"'),
].join(", ")}], [${[
  edge("pull", "prepare"), edge("pull", "dims"), edge("prepare", "wait"), edge("dims", "wait"),
  edge("wait", "load"), edge("load", "counts"), edge("counts", "promote"), edge("counts", "quarantine"),
  edge("promote", "summary"), edge("quarantine", "summary"),
].join(", ")}], "Simulated run #48; synthetic data")])`;

const render = response => renderToStaticMarkup(createElement(Renderer, { response, library, toolProvider: null, publishObservability: false }));
const ids = rows => rows.map(row => `${row.step.id}@${row.depth}`);

test("the parser admits a pipeline and renders one row per step in dependency order", () => {
  validateVisual(pipelineFixture);
  const html = render(pipelineFixture);
  const order = ["Pull orders", "Prepare orders", "daily_dims", "Wait for inputs", "Load regions", "Counts match?", "Promote to prod", "Quarantine", "Record summary"]
    .map(label => html.indexOf(label));
  assert.ok(order.every(position => position >= 0), "every step label must render");
  assert.deepEqual(order, [...order].sort((a, b) => a - b), "rows must follow dependency order, not source order");
  assert.match(html, /role="table"/);
  assert.match(html, /oui-pipeline-gutter/, "edges must render as an SVG gutter");
  assert.match(html, /mismatch/, "branch condition must be shown on its step");
  assert.match(html, /Running/);
  assert.match(html, /1K\/1K/);
  assert.match(html, /8s/, "a measured duration must show in the span column");
});

test("depth is the longest predecessor chain and parallel steps share a depth", () => {
  const steps = ["a", "b", "c", "d"].map(id => ({ id }));
  const rows = orderPipeline(steps, [{ from: "a", to: "b" }, { from: "a", to: "c" }, { from: "b", to: "d" }, { from: "c", to: "d" }, { from: "a", to: "d" }]);
  assert.deepEqual(ids(rows), ["a@0", "b@1", "c@1", "d@2"], "the a->d shortcut must not lift d above its other predecessors");
});

test("a cycle has no pipeline order", () => {
  assert.equal(orderPipeline([{ id: "a" }, { id: "b" }], [{ from: "a", to: "b" }, { from: "b", to: "a" }]), null);
});

test("skip edges get lanes, and a lane is not shared by edges meeting on one row", () => {
  const chain = ["a", "b", "c", "d", "e", "f"];
  const rows = orderPipeline(chain.map(id => ({ id })), chain.slice(1).map((id, i) => ({ from: chain[i], to: id })));
  const lanes = edges => routePipelineEdges(rows, edges).map(route => route.lane);
  assert.deepEqual(lanes([{ from: "a", to: "b" }]), [null], "adjacent rows connect with a straight drop");
  assert.deepEqual(lanes([{ from: "a", to: "d" }, { from: "b", to: "e" }]), [0, 1], "overlapping skip edges need separate lanes");
  assert.deepEqual(lanes([{ from: "a", to: "c" }, { from: "c", to: "e" }]), [0, 1], "edges that meet at row c must not share a lane");
  assert.deepEqual(lanes([{ from: "a", to: "c" }, { from: "d", to: "f" }]), [0, 0], "a lane is reused once its earlier edge has ended");
});

test("invalid pipelines are rejected before rendering", () => {
  const one = (id, state = "ok") => step(id, id, state);
  for (const response of [
    `root = Stack([Pipeline("t", [${one("a")}, ${one("a")}], [], "c")])`,
    `root = Stack([Pipeline("t", [${one("a")}], [${edge("a", "ghost")}], "c")])`,
    `root = Stack([Pipeline("t", [${one("a")}], [${edge("a", "a")}], "c")])`,
    `root = Stack([Pipeline("t", [${one("a")}, ${one("b")}], [${edge("a", "b")}, ${edge("b", "a")}], "c")])`,
    `root = Stack([Pipeline("t", [${one("a", "exploded")}], [], "c")])`,
    `root = Stack([Pipeline("t", [${step("a", "a", "ok", ", progress: 2")}], [], "c")])`,
    `root = Stack([Pipeline("t", [${Array.from({ length: 61 }, (_, i) => one(`s${i}`)).join(", ")}], [], "c")])`,
  ]) assert.throws(() => validateVisual(response), undefined, response.slice(0, 120));
});

test("a streamed partial pipeline stays pending until its required arguments arrive", () => {
  const partial = `root = Stack([Pipeline("nightly_orders", [${step("pull", "Pull orders", "ok")}`;
  assert.doesNotThrow(() => validateVisual(partial, true), "a partial pipeline must be admitted while streaming");
  assert.doesNotMatch(render(partial), /Pull orders/, "like Chart, a pipeline missing required arguments renders nothing yet");
  assert.match(render(`${partial}], [], "Simulated")])`), /Pull orders/, "the completed pipeline renders");
});
