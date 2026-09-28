import assert from "node:assert/strict";
import test from "node:test";

import {
  decisionCardView,
  evidenceLabel,
  frameForSelection,
  partialStoryWindows,
  resolveStoryEvidence,
} from "../app/lib/run-story-model.ts";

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

test("claim evidence resolves to the exact receipt and partial windows disclose omitted rows", () => {
  const receipt = { id: "terminal-1", status: "success" };
  const verdict = { event_id: "quality-1", payload: { state: "pass" } };
  const snapshot = {
    run: { id: "run-1", task: { id: "task-1" } },
    events: [], frames: [], decisions: [],
    receipts: { terminal_run_receipts: [receipt], quality_verdict: verdict, bead_correlations: [] },
  };
  assert.equal(resolveStoryEvidence(snapshot, { kind: "task_terminal_event", id: "terminal-1" }), receipt);
  assert.equal(resolveStoryEvidence(snapshot, { kind: "outcome_quality_verdict", id: "quality-1" }), verdict);
  assert.equal(resolveStoryEvidence(snapshot, { kind: "run_event", id: "outside-page" }), null);
  assert.deepEqual(partialStoryWindows({ events: { returned: 2, total: 7, truncated: true }, frames: { returned: 1, total: 1, truncated: false } }), [
    { section: "events", returned: 2, total: 7 },
  ]);
});

test("evidence labels retain durable kind, id, and optional event sequence", () => {
  assert.equal(evidenceLabel({ kind: "workflow_frame", id: "frame-a" }), "workflow frame · frame-a");
  assert.equal(
    evidenceLabel({ kind: "run_event", id: "event-a", event_seq: 42 }),
    "run event · event-a · seq 42",
  );
});

test("decision card view uses only labeled learned probability and exposes fallback", () => {
  const card = {
    status: { state: "available", reason_code: "validated_decision_evidence" },
    chosen_action: "thin_local",
    effective_action: "frontier",
    confidence: 0.7502601055951177,
    evidence: {
      candidates: [
        { action: "thin_local", probability: 0.7502601055951177, factors: [] },
        { action: "substantive_rlm", probability: 0.24973989440488234, factors: [] },
      ],
      fallback: { reason_codes: ["risk_high"] },
    },
  };

  assert.deepEqual(decisionCardView(card), {
    probability: 0.7502601055951177,
    changedByGate: true,
    fallbackReasons: ["risk_high"],
  });
  assert.equal(
    decisionCardView({ ...card, status: { state: "not_applicable", reason_code: "learned_posterior_unavailable" } }).probability,
    null,
  );
});
