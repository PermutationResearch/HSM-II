import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Renderer } from "@openuidev/react-lang";
import { library } from "../library.mjs";
import { validateVisual } from "../validate.mjs";
import { Memory } from "../../../services/companyos-durable/memory.mjs";
import { memoryTreeOpenUI } from "../../../services/companyos-durable/memory-tree-visual.mjs";

const render = response => renderToStaticMarkup(createElement(Renderer, { response, library, toolProvider: null, publishObservability: false }));
const line = (first, level, state = "built", extra = "") => `{first: ${first}, last: ${first + 2 ** level - 1}, level: ${level}, state: "${state}"${extra}}`;
const tree = (messages, lines) => `root = Stack([MemoryTree("Chat memory", ${messages}, 900, 128000, [${lines.join(", ")}], "Source: memory store")])`;

test("a real memory snapshot round-trips through the service generator into a rendered tree", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "openui-memory-tree-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  let n = 0;
  const memory = Memory.open(join(dir, "memory.sqlite"), {
    summarize: async () => ({ role: "assistant", content: [{ type: "text", text: `point ${n++} "quoted"` }] }),
    limits: { node: 64, view: 200 },
  });
  t.after(() => memory.close());
  memory.append(Array.from({ length: 12 }, (_, i) => ({ kind: "user", text: `m${i} ${"x".repeat(80)}`, entry: 100 + i })), 111);
  await memory.settle();

  const snapshot = memory.snapshot();
  assert.ok(snapshot.view.lines.some(item => item.l > 0), "precondition: the 200-byte budget must merge at least one pair");
  const source = memoryTreeOpenUI(snapshot);
  validateVisual(source);
  const html = render(source);

  assert.match(html, /12 messages in \d+ lines/, "totals come from the snapshot");
  assert.equal((html.match(/class="oui-memtree-row"/g) ?? []).length, snapshot.view.lines.length, "one row per view line");
  assert.equal((html.match(/class="oui-memtree-seg /g) ?? []).length, snapshot.view.lines.length, "one coverage segment per view line");
  assert.match(html, /&quot;quoted&quot;/, "summary text stays inert");
  assert.match(html, /L[1-9]\d* · \d+ messages/, "at least one merged line shows its level and coverage");
});

test("unbuilt and failed lines render their state without a summary", () => {
  const html = render(tree(4, [line(0, 1, "built", ', bytes: 40, summary: "early talk"'), line(2, 0, "failed"), line(3, 0, "waiting")]));
  assert.match(html, /early talk/);
  assert.match(html, /Failed/);
  assert.match(html, /Not summarized yet/);
  assert.match(html, /2 not summarized/);
});

test("lines that do not tile the log with aligned tree nodes are rejected", () => {
  for (const [label, response] of [
    ["gap", tree(4, [line(0, 1), line(3, 0)])],
    ["overlap", tree(3, [line(0, 1), line(1, 0)])],
    ["misaligned node", tree(4, [line(0, 0), line(1, 1), line(3, 0)])],
    ["wrong span", tree(2, [`{first: 0, last: 1, level: 0, state: "built"}`])],
    ["short coverage", tree(5, [line(0, 2)])],
    ["unknown state", tree(1, [line(0, 0, "lost")])],
  ]) assert.throws(() => validateVisual(response), undefined, label);
  assert.doesNotThrow(() => validateVisual(tree(6, [line(0, 2), line(4, 1)])), "an aligned tiling is accepted");
});
