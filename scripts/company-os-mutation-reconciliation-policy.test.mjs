import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const policy = readFileSync(
  join(ROOT, "docs/company-os/MUTATION_RECEIPT_RECONCILIATION_POLICY.md"),
  "utf8",
);
const dialogue = readFileSync(join(ROOT, "src/company_os/dialogue_api.rs"), "utf8");
const workflowFrames = readFileSync(
  join(ROOT, "src/company_os/workflow_frame_operations.rs"),
  "utf8",
);

test("policy names every two-phase receipt family and both sides of the handoff", () => {
  for (const family of [
    "authored_dialogue_ingest_requested",
    "authored_dialogue_rewind_requested",
    "authored_dialogue_fork_requested",
    "workflow_frame_successor_preparation_requested",
    "reconciliation_required",
  ]) {
    assert.match(policy, new RegExp(family.replaceAll("_", "[_]")));
  }
  assert.match(policy, /no cross-system atomicity claim/i);
  assert.match(policy, /SQL-role isolation and independent review remain separate\s+gates/);
});

test("dialogue code records intent before sidecar completion and exposes idempotent keys", () => {
  assert.match(dialogue, /record_dialogue_intent_tx/);
  assert.match(dialogue, /requested_action = format!\("\{action\}_requested"\)/);
  assert.match(dialogue, /if let Some\(existing\) = existing/);
  assert.match(dialogue, /record_receipt\(/);
  const routeSlices = [
    ["async fn post_ingest", "fn internal_msg", "ingest_turn_db("],
    ["async fn post_rewind", "struct ForkBody", "company_sessions_root("],
    ["async fn post_fork", "#[cfg(test)]", "company_sessions_root("],
  ];
  for (const [startMarker, endMarker, sideEffectMarker] of routeSlices) {
    const start = dialogue.indexOf(startMarker);
    const end = dialogue.indexOf(endMarker, start);
    const route = dialogue.slice(start, end);
    assert.ok(
      route.indexOf("record_dialogue_intent_tx(") < route.indexOf(sideEffectMarker),
      `${startMarker} must record its intent before sidecar work`,
    );
  }
});

test("successor preparation records its request before orchestration", () => {
  assert.match(workflowFrames, /record_successor_preparation_request_tx/);
  assert.match(workflowFrames, /workflow_frame_successor_preparation_requested/);
  assert.match(workflowFrames, /prepare_successor_fork\(/);
  assert.ok(
    workflowFrames.indexOf("record_successor_preparation_request_tx(")
      < workflowFrames.indexOf("prepare_successor_fork("),
    "successor request receipt must precede fork/task/intent orchestration",
  );
});
