import assert from "node:assert/strict";
import { test } from "node:test";
import { parseWorldRepair, parseWorldRepairIncident, worldRepairStageLabel, parseWorldRepairEnrollment, worldRepairEnrollmentBody } from "../app/lib/living-world.ts";

test("repair parsing retains the authority chain without exposing captured arguments or state", () => {
  const row = parseWorldRepair({ id: "episode-1", name: "invoice-total", stage: "verified", occurrence_count: 3, generation: 4,
    task_id: "task-1", bead_id: "hsm-repair", candidate_version_id: "candidate-1", verification_id: "verify-1", verifier_run_id: "run-1",
    snapshot: { password: "secret" }, args: ["private"], last_error: null, updated_at: "2026-10-10T01:00:00Z" });
  assert.equal(row.id, "episode-1");
  assert.equal(row.beadId, "hsm-repair");
  assert.equal(row.taskId, "task-1");
  assert.equal(row.candidateVersionId, "candidate-1");
  assert.equal(row.verificationId, "verify-1");
  assert.equal(row.verifierRunId, "run-1");
  assert.equal(row.occurrenceCount, 3);
  assert.equal(row.generation, 4);
  assert.equal(row.lastError, undefined);
  assert.doesNotMatch(JSON.stringify(row), /secret|private|snapshot/);
});

test("incomplete verification and human acceptance never display verified completion", () => {
  assert.equal(worldRepairStageLabel("accepted"), "Accepted; verification required");
  assert.equal(worldRepairStageLabel("verified"), "Verified; awaiting completion receipts");
  assert.equal(worldRepairStageLabel("closed"), "Verified and closed");
  assert.equal(worldRepairStageLabel("reconciliation_required"), "External state needs reconciliation");
  assert.equal(worldRepairStageLabel("authority_refused"), "Permission refused");
  assert.equal(worldRepairStageLabel("future_stage"), "future stage");
  assert.equal(parseWorldRepair({ id: "x" }), null);
});


test("unassigned incidents preserve reviewed disposition and source identity without private reproduction", () => {
  const incident = parseWorldRepairIncident({ source_event_id: "failure-1", disposition: "context_unavailable", name: "ratio", created_at: "2026-10-10T00:00:00Z", context: { args: ["private"], state: { password: "secret" } } });
  assert.equal(incident.sourceEventId, "failure-1");
  assert.equal(incident.disposition, "context_unavailable");
  assert.doesNotMatch(JSON.stringify(incident), /private|password|secret|context":/);
  assert.equal(parseWorldRepairIncident({ source_event_id: "failure-1" }), null);
});


test("enrollment requires an explicit valid policy and preserves unattended authority while paused", () => {
  const builder = "33333333-3333-4333-8333-333333333333";
  const paused = { workspaceId: "workspace-1", ledgerPath: "/workspace/.beads", observe: true, publish: false, unattended: true, builderAgentId: builder };
  assert.deepEqual(worldRepairEnrollmentBody(paused), { workspace_id: "workspace-1", ledger_path: "/workspace/.beads", observe: true, publish: false, unattended: true, builder_agent_id: builder });
  assert.throws(() => worldRepairEnrollmentBody({ ...paused, observe: false, publish: true }), /observation/i);
  assert.throws(() => worldRepairEnrollmentBody({ ...paused, workspaceId: " " }), /workspace/i);
  assert.throws(() => worldRepairEnrollmentBody({ ...paused, ledgerPath: " " }), /ledger/i);
  assert.throws(() => worldRepairEnrollmentBody({ ...paused, workspaceId: "w".repeat(201) }), /workspace/i);
  assert.throws(() => worldRepairEnrollmentBody({ ...paused, ledgerPath: "l".repeat(2001) }), /ledger/i);
  assert.throws(() => worldRepairEnrollmentBody({ ...paused, builderAgentId: undefined }), /builder/i);
  assert.throws(() => worldRepairEnrollmentBody({ ...paused, builderAgentId: "not-a-uuid" }), /builder/i);
  const parsed = parseWorldRepairEnrollment({ workspace_id: "workspace-1", ledger_path: "/workspace/.beads", observe: true, publish: false, unattended: true, builder_agent_id: builder, decision_receipt_id: "receipt-1", private_data: "secret" });
  assert.equal(parsed.unattended, true);
  assert.equal(parsed.builderAgentId, builder);
  assert.equal(parsed.decisionReceiptId, "receipt-1");
  assert.doesNotMatch(JSON.stringify(parsed), /secret/);
  assert.equal(parseWorldRepairEnrollment({ workspace_id: "workspace-1", ledger_path: "x", observe: true, publish: "false", unattended: false }), null);
});
