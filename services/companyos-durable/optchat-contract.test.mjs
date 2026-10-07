// Conformance with the one OptChat schema (docs/company-os/optchat.v1.json).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { DEFAULT_LIMITS, PLACEHOLDER } from "./memory.mjs";
import { entryMessages } from "./memory-extension.mjs";
import { worldText, WORLD_KIND } from "./world.mjs";

const contract = JSON.parse(
  readFileSync(new URL("../../docs/company-os/optchat.v1.json", import.meta.url), "utf8"),
);

test("limits and the unbuilt placeholder match the contract", () => {
  assert.equal(contract.algorithm, "optchat-binary-v1");
  assert.equal(DEFAULT_LIMITS.node, contract.limits.node_bytes);
  assert.equal(DEFAULT_LIMITS.view, contract.limits.view_bytes);
  assert.equal(DEFAULT_LIMITS.cap, contract.limits.message_cap_chars);
  assert.equal(PLACEHOLDER, contract.unbuilt_placeholder);
});

test("every kind this memory writes is a contract kind", () => {
  const at = { timestamp: Date.parse("2026-10-07T00:00:00Z") };
  const emitted = [
    ...entryMessages({ id: "1", kind: "pi.user", model: [{ ...at, content: "hi" }] }, 100),
    ...entryMessages({
      id: "2",
      kind: "pi.assistant",
      model: [{ ...at, content: [{ type: "text", text: "ok" }, { type: "toolCall", name: "zoom", arguments: {} }] }],
    }, 100),
    ...entryMessages({ id: "3", kind: "pi.tool-result", model: [{ ...at, content: "done" }] }, 100),
  ].map((item) => item.kind);
  for (const kind of [...emitted, WORLD_KIND]) {
    assert.ok(contract.kinds.includes(kind), `${kind} is not in the OptChat contract`);
  }
});

test("world lines use the contract's line format", () => {
  const line = worldText({ id: "e-1", kind: "accepted", name: "invoice-total", actor: "alice", payload: {} });
  assert.match(line, /^world: /, "a world message renders as '<kind>: <text>'");
});
