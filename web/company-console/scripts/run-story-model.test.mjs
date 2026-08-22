import assert from "node:assert/strict";
import test from "node:test";

import { evidenceLabel, frameForSelection } from "../app/lib/run-story-model.ts";

function story() {
  return {
    frames: [
      { id: "frame-a", node_id: "implement", attempt: 1 },
      { id: "frame-b", node_id: "review", attempt: 1 },
    ],
  };
}

test("frame selection is identity-only and falls back to the first server frame", () => {
  assert.equal(frameForSelection(story(), "frame-b")?.id, "frame-b");
  assert.equal(frameForSelection(story(), "missing")?.id, "frame-a");
  assert.equal(frameForSelection({ frames: [] }, null), null);
});

test("evidence labels retain durable kind, id, and optional event sequence", () => {
  assert.equal(evidenceLabel({ kind: "workflow_frame", id: "frame-a" }), "workflow frame · frame-a");
  assert.equal(
    evidenceLabel({ kind: "run_event", id: "event-a", event_seq: 42 }),
    "run event · event-a · seq 42",
  );
});
