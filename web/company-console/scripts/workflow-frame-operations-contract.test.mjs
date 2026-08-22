import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(ROOT, path), "utf8");

test("selected frames expose one server-authored operation preview", () => {
  const client = read("app/lib/run-story.ts");
  const inspector = read("app/components/console/RunStoryInspector.tsx");
  const operations = read("app/components/console/RunStoryFrameOperations.tsx");

  assert.match(client, /workflow-frames\/\$\{encodeURIComponent\(frameId\)\}\/operations\/preview/);
  assert.match(client, /hsm\.company_os\.workflow_frame_operation_preview\.v1/);
  assert.match(client, /successor\/prepare/);
  assert.match(client, /prepareSuccessorFork/);
  assert.match(inspector, /RunStoryFrameOperations/);
  assert.match(inspector, /frame\.checkpoint/);
  assert.match(operations, /Preview state change/);
  assert.match(operations, /preview\.refusals/);
  assert.match(operations, /preview\.replay_plan\.counts/);
  assert.match(operations, /preview\.state_effects\.invalidated_in_successor/);
});

test("the Console cannot imply a mutation before full lineage receipts exist", () => {
  const operations = read("app/components/console/RunStoryFrameOperations.tsx");
  const client = read("app/lib/run-story.ts");

  assert.match(operations, /Confirmation unavailable/);
  assert.match(operations, /preview\.confirmation\.reason/);
  assert.match(client, /required_receipts/);
  assert.doesNotMatch(operations, /capability_hash|confirmOperation|method:\s*["']POST["']/);
});

test("successor preparation keeps the explicit branch-to-run handoff", () => {
  const client = read("app/lib/run-story.ts");
  assert.match(client, /source_checkpoint_id/);
  assert.match(client, /SuccessorForkBranchInput/);
  assert.match(client, /workflow_frame_successor_preparation\.v1/);
  assert.match(client, /preparation_key/);
});
