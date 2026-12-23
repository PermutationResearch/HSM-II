import assert from "node:assert/strict";
import test from "node:test";

import { orderBeadRows } from "../app/lib/bead-rows.ts";

/**
 * Behavior proof for the Task graph row layout: prerequisites sit above the
 * work they unblock, depth is the longest prerequisite chain, and cycles are
 * flagged instead of silently ordered.
 */

const node = (id) => ({ id, label: id });
const edge = (from, to, relation = "blocks") => ({ from, to, relation });

function layout(rows) {
  return rows.map((row) => `${row.node.id}@${row.depth}${row.inCycle ? "!" : ""}`);
}

test("prerequisites are listed above the tasks they unblock", () => {
  const rows = orderBeadRows([node("deploy"), node("build"), node("test")], [
    edge("build", "test"),
    edge("test", "deploy"),
  ]);

  assert.deepEqual(layout(rows), ["build@0", "test@1", "deploy@2"], "chain must read top to bottom");
});

test("depth is the longest prerequisite chain, not the shortest", () => {
  // a -> b -> c -> d, plus a shortcut a -> d: d still waits on c.
  const rows = orderBeadRows([node("a"), node("b"), node("c"), node("d")], [
    edge("a", "b"),
    edge("b", "c"),
    edge("c", "d"),
    edge("a", "d"),
  ]);

  assert.deepEqual(layout(rows), ["a@0", "b@1", "c@2", "d@3"], "the shortcut must not pull d above c");
});

test("parallel branches share a depth and join below both", () => {
  const rows = orderBeadRows([node("pull"), node("prepare"), node("dims"), node("load")], [
    edge("pull", "prepare"),
    edge("pull", "dims"),
    edge("prepare", "load"),
    edge("dims", "load"),
  ]);

  assert.deepEqual(layout(rows), ["pull@0", "prepare@1", "dims@1", "load@2"], "branches sit side by side in depth");
});

test("tasks on a cycle follow the ordered rows and are flagged", () => {
  const rows = orderBeadRows([node("x"), node("y"), node("root")], [
    edge("x", "y"),
    edge("y", "x"),
  ]);

  assert.deepEqual(layout(rows), ["root@0", "x@0!", "y@0!"], "cycle members must be flagged, not ordered");
});

test("edges to unknown tasks and self-edges do not affect the layout", () => {
  const rows = orderBeadRows([node("a"), node("b")], [
    edge("a", "a"),
    edge("ghost", "b"),
    edge("a", "missing"),
  ]);

  assert.deepEqual(layout(rows), ["a@0", "b@0"], "dangling and self edges are ignored");
});
