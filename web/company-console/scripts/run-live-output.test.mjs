import assert from "node:assert/strict";
import test from "node:test";
import {
  appendLiveOutput,
  MAX_LIVE_OUTPUT_VISIBLE_CHARS,
} from "../app/lib/run-live-output.ts";

test("live output view bounds retained text and records omitted items", () => {
  let view = { lines: [], chars: 0, omitted: 0 };
  const line = "x".repeat(16 * 1024);
  for (let seq = 1; seq <= 2000; seq += 1) {
    view = appendLiveOutput(view, { seq, stream: "assistant", text: line });
  }
  assert.ok(view.chars <= MAX_LIVE_OUTPUT_VISIBLE_CHARS);
  assert.ok(view.omitted > 0, "older output must be visibly accounted for");
  assert.equal(view.lines.at(-1).seq, 2000);
  assert.equal(view.lines.reduce((total, item) => total + item.text.length, 0), view.chars);
});
