import test from "node:test";
import assert from "node:assert/strict";
import {
  BEAD_ROUTING_SCHEMA,
  EQUIVALENCE_REPORT_SCHEMA,
  FLAT_BEAD_SAVED_VIEWS,
  FLAT_BEAD_SWARM_POLICY,
  FLAT_BEAD_TYPED_EDGES,
  MEMORY_PROMOTION_SCHEMA,
  READY_WORK_SCHEMA,
  REGION_RUN_SCHEMA,
  TASK_ENVELOPE_SCHEMA,
  TASK_ENVELOPE_ALLOWED_SOURCES,
  buildMemoryPromotionEvidence,
  buildReadyWorkSnapshot,
  buildRegionRunReport,
  normalizeTaskEnvelope,
  resolveEnvelopeEquivalence,
  routeFlatBead,
} from "../app/lib/persona-assistant-adaptation.mjs";

test("all intake channels normalize to one task envelope schema", () => {
  const shared = {
    sourceRef: "SHOP-123",
    intent: "checkout.failure",
    priority: "high",
    projectHint: "commerce",
    customerHint: "acme",
    evidenceRefs: ["screenshots/checkout.png"],
  };

  const envelopes = TASK_ENVELOPE_ALLOWED_SOURCES.map((source) =>
    normalizeTaskEnvelope({ ...shared, source }),
  );

  for (const envelope of envelopes) {
    assert.equal(envelope.schema, TASK_ENVELOPE_SCHEMA);
    assert.equal(envelope.intent, "checkout.failure");
    assert.equal(envelope.projectHint, "commerce");
    assert.equal(envelope.customerHint, "acme");
    assert.ok(envelope.dedupeKeys.includes("customer-ref:acme:SHOP-123"));
    assert.ok(envelope.tags.includes(`source:${envelope.source}`));
    assert.ok(envelope.tags.includes(`surface:${envelope.source}`));
    assert.ok(envelope.tags.includes("intent:checkout-failure"));
  }
});

test("equivalence resolution runs before flat bead routing", () => {
  const envelope = normalizeTaskEnvelope({
    source: "ticket",
    sourceRef: "SHOP-123",
    intent: "checkout.failure",
    projectHint: "commerce",
    customerHint: "acme",
  });

  const equivalence = resolveEnvelopeEquivalence(envelope, [
    {
      id: "bead-existing-checkout",
      sourceRef: "SHOP-123",
      intent: "checkout.failure",
      projectHint: "commerce",
      customerHint: "acme",
      dedupeKeys: ["customer-ref:acme:SHOP-123"],
    },
  ]);
  const routing = routeFlatBead(envelope, equivalence);

  assert.equal(equivalence.schema, EQUIVALENCE_REPORT_SCHEMA);
  assert.equal(equivalence.decision, "equivalent_existing_bead");
  assert.equal(equivalence.targetBeadId, "bead-existing-checkout");
  assert.equal(routing.schema, BEAD_ROUTING_SCHEMA);
  assert.equal(routing.mode, "attach_to_existing_flat_bead");
  assert.equal(routing.beadId, "bead-existing-checkout");
});

test("new routes keep beads flat and push hierarchy into tags and typed edges", () => {
  const envelope = normalizeTaskEnvelope({
    source: "manual",
    sourceRef: "ops-briefing",
    intent: "daily.ops.briefing",
    projectHint: "operations",
    customerHint: "acme",
    evidenceRefs: ["briefing.md"],
  });
  const routing = routeFlatBead(envelope, resolveEnvelopeEquivalence(envelope, []));

  assert.equal(routing.mode, "create_flat_bead");
  assert.match(routing.hierarchyPolicy, /beads_are_flat_nodes/);
  assert.equal(routing.swarmPolicy, FLAT_BEAD_SWARM_POLICY);
  assert.ok(routing.tags.includes("flat-bead"));
  assert.deepEqual(
    routing.typedEdges.map((edge) => edge.type),
    ["depends_on", "evidence_for"],
  );
  assert.deepEqual(routing.allowedTypedEdges, FLAT_BEAD_TYPED_EDGES);
  assert.deepEqual(routing.savedViews, FLAT_BEAD_SAVED_VIEWS);
  assert.deepEqual(routing.routingRules.savedViews, ["Customer evidence", "Ready work", "TRL proof"]);
  assert.equal(routing.routingRules.project, "operations");
  assert.equal(routing.routingRules.customer, "acme");
  assert.equal(routing.routingRules.intent, "daily.ops.briefing");
  assert.ok(routing.blockedPatternsRejected.includes("swarm_per_intake_channel"));
  assert.ok(routing.blockedPatternsRejected.includes("subtask_tree_as_source_of_truth"));
});

test("ready-work snapshot recommends unblocked high-leverage work", () => {
  const snapshot = buildReadyWorkSnapshot([
    { id: "a", title: "Done dependency", state: "done" },
    { id: "b", title: "Blocked task", priority: "urgent", dependencies: ["c"] },
    { id: "c", title: "Open dependency", priority: "normal" },
    { id: "d", title: "Critical verifier", priority: "high", unblocks: ["e", "f"], evidenceRefs: ["trace.jsonl"] },
  ]);

  assert.equal(snapshot.schema, READY_WORK_SCHEMA);
  assert.equal(snapshot.recommendedNext.id, "d");
  assert.equal(snapshot.ready[0].whyNext, "high priority; unblocks 2; evidence refs 1");
  assert.equal(snapshot.blocked.find((task) => task.id === "b").blockedReason, "dependency_not_complete");
});

test("memory promotion is blocked without evidence confidence and anti-pattern path", () => {
  const blocked = buildMemoryPromotionEvidence({
    rule: "Prefer dry-run before customer writes.",
    confidence: 0.9,
  });
  const promoted = buildMemoryPromotionEvidence({
    rule: "Prefer dry-run before customer writes.",
    confidence: 0.91,
    evidenceRefs: ["trace.jsonl", "verifier_verdict.json"],
    antiPatternPath: "anti_pattern_warning.json",
  });

  assert.equal(blocked.schema, MEMORY_PROMOTION_SCHEMA);
  assert.equal(blocked.available, false);
  assert.match(blocked.unavailable_reason, /evidence_refs/);
  assert.match(blocked.unavailable_reason, /anti_pattern_path/);
  assert.equal(promoted.available, true);
  assert.equal(promoted.promoted, true);
});

test("region reports model asupersync-style ownership cancellation and replay evidence", () => {
  const report = buildRegionRunReport({
    parentRunId: "run-1",
    regionId: "region-1",
    childWork: [
      { id: "child-a", status: "done", joined: true, evidenceRefs: ["tool_evidence.jsonl"] },
      { id: "child-b", status: "cancelled", joined: true, evidenceRefs: ["cancellation_drain_report.json"] },
    ],
    cancellation: { requested: true, drained: true, finalized: true, cleanupBudgetMs: 1500 },
    rollbackEvidence: ["rollback_plan.json"],
  });

  assert.equal(report.schema, REGION_RUN_SCHEMA);
  assert.equal(report.available, true);
  assert.equal(report.losslessCancellationClaimAllowed, true);
  assert.equal(report.deterministicReplayReady, true);
  assert.equal(report.cancellation.cleanupBudgetMs, 1500);
});
