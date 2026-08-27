import assert from "node:assert/strict";
import test from "node:test";

import { ComputerInputSchema, ObserveInputSchema } from "./contracts.js";

const FRAME_ID = "00000000-0000-4000-8000-000000000010";
const SNAPSHOT_ID = "00000000-0000-4000-8000-000000000011";

test("observe schema is the strict caller-owned subset of the central wire body", () => {
  assert.equal(ObserveInputSchema.safeParse({ idempotency_key: "observe-1" }).success, true);
  assert.equal(ObserveInputSchema.safeParse({
    idempotency_key: "observe-1",
    schema: "caller-must-not-select-wire-schema",
  }).success, false);
  assert.equal(ObserveInputSchema.safeParse({
    idempotency_key: "observe-1",
    command: "osascript -e unsafe",
  }).success, false);
});

test("all coordinate operations require immutable frame identity and coordinates", () => {
  for (const operation of ["click", "double_click", "move", "scroll"] as const) {
    const valid = {
      idempotency_key: `computer-${operation}`,
      operation,
      frame_id: FRAME_ID,
      x: 120,
      y: 80,
    };
    assert.equal(ComputerInputSchema.safeParse(valid).success, true, operation);
    assert.equal(ComputerInputSchema.safeParse({ ...valid, frame_id: undefined }).success, false, operation);
    assert.equal(ComputerInputSchema.safeParse({ ...valid, x: undefined }).success, false, operation);
  }
});

test("semantic operations require immutable snapshot identity and node reference", () => {
  for (const operation of ["focus_node", "set_value"] as const) {
    const valid = {
      idempotency_key: `computer-${operation}`,
      operation,
      snapshot_id: SNAPSHOT_ID,
      node_ref: "node-42",
      ...(operation === "set_value" ? { text: "replacement" } : {}),
    };
    assert.equal(ComputerInputSchema.safeParse(valid).success, true, operation);
    assert.equal(ComputerInputSchema.safeParse({ ...valid, snapshot_id: undefined }).success, false, operation);
    assert.equal(ComputerInputSchema.safeParse({ ...valid, node_ref: undefined }).success, false, operation);
  }
});

test("text and key operations require their value and an immutable observation fence", () => {
  assert.equal(ComputerInputSchema.safeParse({
    idempotency_key: "computer-type",
    operation: "type_text",
    frame_id: FRAME_ID,
    text: "hello",
  }).success, true);
  assert.equal(ComputerInputSchema.safeParse({
    idempotency_key: "computer-type",
    operation: "type_text",
    text: "hello",
  }).success, false);
  assert.equal(ComputerInputSchema.safeParse({
    idempotency_key: "computer-key",
    operation: "key",
    snapshot_id: SNAPSHOT_ID,
    key: "ENTER",
  }).success, true);
  assert.equal(ComputerInputSchema.safeParse({
    idempotency_key: "computer-key",
    operation: "key",
    frame_id: FRAME_ID,
  }).success, false);
});

test("computer schema rejects caller wire schemas, shell fields, and ambient execution postconditions", () => {
  const input = {
    idempotency_key: "computer-1",
    operation: "click" as const,
    frame_id: FRAME_ID,
    x: 1,
    y: 2,
  };
  assert.equal(ComputerInputSchema.safeParse({ ...input, schema: "caller-schema" }).success, false);
  assert.equal(ComputerInputSchema.safeParse({ ...input, shell: "sh" }).success, false);
  assert.equal(ComputerInputSchema.safeParse({ ...input, command: "open -a Terminal" }).success, false);
  assert.equal(ComputerInputSchema.safeParse({ ...input, actions: [] }).success, false);
  assert.equal(ComputerInputSchema.safeParse({
    ...input,
    postcondition: { nested: { command: "anything" } },
  }).success, false);
});
