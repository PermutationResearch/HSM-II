import assert from "node:assert/strict";
import test from "node:test";

import {
  buildRecurringOverridePatterns,
  outcomeEvidenceLabel,
} from "../app/components/workspace/recurring-overrides-model.ts";

function story(episodeId, { mature = false, mode = "human" } = {}) {
  return {
    schema: "hsm.company_os.decision_story.v1",
    decision_key: "capacity:next-week",
    open: {
      episode_id: episodeId,
      question: "Where should next week's capacity go?",
      alternatives: [
        { key: "balanced", label: "Balanced" },
        { key: "priority", label: "Priority" },
      ],
      opened_at: "2026-09-14T12:00:00Z",
    },
    recommendations: [{ option_key: "balanced", rationale: "Protect the planned mix." }],
    interventions: [{
      kind: "override",
      selected_option_key: "priority",
      actor_ref: "role:operator",
      rationale: "A customer escalated.",
      reason_codes: ["missing_context"],
      missing_context: [{ key: "customer_escalation", detail: "A customer escalated.", evidence_ref: null }],
    }],
    resolution: { option_key: "priority", mode, decided_by: "role:operator", authority_ref: "approval:1", decided_at: "2026-09-14T12:02:00Z" },
    outcomes: mature ? [{ status: "mature", summary: "Observed after the horizon." }] : [],
  };
}

test("a possible lesson needs overrides from two distinct decision episodes", () => {
  assert.deepEqual(buildRecurringOverridePatterns([story("episode-1"), story("episode-1")]), []);

  const patterns = buildRecurringOverridePatterns([story("episode-1"), story("episode-2")]);
  assert.equal(patterns.length, 1);
  assert.equal(patterns[0].occurrences.length, 2);
  assert.equal(patterns[0].selectedOption, "Priority");
  assert.equal(patterns[0].recommendedOption, "Balanced");
});

test("outcome evidence remains evidence, not a success claim", () => {
  const [pattern] = buildRecurringOverridePatterns([story("episode-1", { mature: true }), story("episode-2")]);

  assert.equal(pattern.matureOutcomeEpisodeCount, 1);
  const label = outcomeEvidenceLabel(pattern);
  assert.equal(label, "Mature outcome evidence is attached to 1 of 2 decisions.");
  assert.doesNotMatch(label, /success|improved|roi/i);
});

test("an automated resolution is not treated as an enacted human override", () => {
  assert.deepEqual(buildRecurringOverridePatterns([
    story("episode-1", { mode: "automated" }),
    story("episode-2", { mode: "automated" }),
  ]), []);
});
