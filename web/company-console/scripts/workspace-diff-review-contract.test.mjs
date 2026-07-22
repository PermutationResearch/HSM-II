import assert from "node:assert/strict";
import test from "node:test";
import { readFile } from "node:fs/promises";

const panelPath = new URL("../app/components/workspace/WorkspaceDiffReviewPanel.tsx", import.meta.url);

test("workspace diff review is a bounded local-only presentation surface", async () => {
  const source = await readFile(panelPath, "utf8");

  assert.match(source, /@pierre\/diffs\/react/);
  assert.match(source, /MAX_LOCAL_PATCH_BYTES/);
  assert.match(source, /diffStyle: "unified"/);
  assert.match(source, /diffStyle: "split"/);
  assert.match(source, /enableLineSelection: true/);
  assert.match(source, /controlledSelection: true/);
  assert.match(source, /onLineSelected: setSelectedLines/);
  assert.match(source, /metrics=\{VIRTUAL_PATCH_METRICS\}/);
  assert.match(source, /aria-label="Changed files"/);
  assert.match(source, /aria-live="polite"/);
  assert.match(source, /Local presentation only/);
  assert.match(source, /Governed actions pending/);
  assert.match(source, /Review evidence pending/);
  assert.doesNotMatch(source, /\bfetch\s*\(/);
  assert.doesNotMatch(source, /https?:\/\//);
});
