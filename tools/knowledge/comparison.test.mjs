import assert from "node:assert/strict";
import test from "node:test";
import { sessionUsage, turnTimings } from "./comparison.mjs";

const started = "2026-12-29T12:00:00.000Z";
const epoch = Date.parse(started);
const calls = [
  { timestamp: epoch + 1200, duration: 1700.4 },
  { timestamp: epoch + 3200, duration: 1299.7 },
];

test("dispatch, inference across tool calls and residual time sum to the GUI turn", () => {
  assert.deepEqual(turnTimings(started, 4700, calls), {
    dispatchMs: 1200,
    modelMs: 3000,
    remainderMs: 500,
  });
});

test("do not assign missing, unpaired or concurrent inference to UI latency", () => {
  for (const bad of [[], [{}], [calls[0], calls[0]], [{ ...calls[0], duration: -1 }]])
    assert.equal(turnTimings(started, 4700, bad), null);
  assert.equal(turnTimings(started, 4000, calls), null);
});

test("OMP auxiliary prediction costs stay out of foreground output and are counted once", () => {
  const usage = { output: 14, cost: { total: 0.001 } };
  const event = { type: "model_usage", purpose: "composer-prediction", usage };
  const result = sessionUsage([
    { type: "message", message: { role: "assistant", usage } },
    { type: "message", message: { role: "toolResult", usage } },
    { ...event, purpose: "other" },
    event,
  ]);
  const expected = {
    calls: 1,
    output: 14,
    usd: 0.001,
    missing: 0,
    reasoning: null,
    reasoningCalls: 0,
  };
  assert.deepEqual(result, { assistant: expected, predictions: expected });
});

test("an unmetered tool call invalidates token and cost comparisons but keeps the call count", () => {
  for (const usage of [undefined, { output: 0, cost: { total: 0 } }, { output: 5 }]) {
    const events = [usage, { output: 10, cost: { total: 0 } }].map((value) => ({
      type: "message",
      message: { role: "assistant", usage: value },
    }));
    assert.deepEqual(sessionUsage(events).assistant, {
      calls: 2,
      output: null,
      usd: null,
      missing: 1,
      reasoning: null,
      reasoningCalls: 0,
    });
  }
});

test("reasoning is included in output and only explicitly metered calls contribute", () => {
  const events = [6, 0, undefined, -1, 12, 0.5].map((reasoningTokens) => ({
    type: "message",
    message: {
      role: "assistant",
      usage: { output: 10, reasoningTokens, cost: { total: 0 } },
    },
  }));
  const { assistant, predictions } = sessionUsage(events);
  assert.equal(assistant.output, 60);
  assert.equal(assistant.reasoning, 6);
  assert.equal(assistant.reasoningCalls, 2);
  assert.equal(predictions.reasoning, null);
  assert.equal(sessionUsage([events[1]]).assistant.reasoning, 0);
});
