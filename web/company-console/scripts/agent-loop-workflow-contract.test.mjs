import test from "node:test";
import assert from "node:assert/strict";
import {
  agentLoopRoutineTemplates,
  agentLoopWorkflowPlans,
  compileAgentLoopWorkflow,
  compileAgentLoopWorkflowRunEvent,
} from "../app/lib/agent-loop-routines.ts";

test("agent loop routines compile to deterministic workflow plans", () => {
  assert.equal(agentLoopWorkflowPlans.length, 4);

  for (const plan of agentLoopWorkflowPlans) {
    assert.equal(plan.schema, "company_os.company_workflow_plan.v1");
    assert.equal(plan.persistence.eventType, "company_workflow_plan");
    assert.equal(plan.persistence.verifiedRunProjection, true);
    assert.ok(plan.phases.length >= 1);
    assert.ok(plan.budget.maxSubagents >= 1);
    assert.ok(plan.phases.every((phase) => phase.mode === "pipeline" || phase.mode === "parallel"));
    assert.ok(plan.phases.flatMap((phase) => phase.steps).every((step) => step.outputSchema.endsWith("_v1")));
  }
});

test("workflow plans keep specialist fan-out where it helps", () => {
  const executionTemplate = agentLoopRoutineTemplates.find((template) => template.id === "agent-loop-prd-to-execution");
  const verificationTemplate = agentLoopRoutineTemplates.find((template) => template.id === "agent-loop-execution-to-self-verification");
  assert.ok(executionTemplate);
  assert.ok(verificationTemplate);
  const execution = compileAgentLoopWorkflow(executionTemplate);
  const verification = compileAgentLoopWorkflow(verificationTemplate);

  assert.equal(execution.phases[0].mode, "parallel");
  assert.deepEqual(
    execution.phases[0].steps.map((step) => step.agent),
    ["execution_planner", "tool_result_summarizer"],
  );
  assert.equal(verification.phases[0].mode, "parallel");
  assert.ok(verification.phases[0].steps.some((step) => step.agent === "self_verifier"));
});

test("workflow plans can be persisted as run execution events", () => {
  const event = compileAgentLoopWorkflowRunEvent(agentLoopRoutineTemplates[0]);

  assert.equal(event.event_type, "company_workflow_plan");
  assert.equal(event.phase, "planned");
  assert.equal(event.payload.grammar, "company_os.company_workflow_plan.v1");
  assert.equal(event.payload.workflow_plan.routineId, "agent-loop-idea-to-prd");
  assert.equal(event.payload.workflow_plan.phases[0].steps[0].agent, "tool_result_summarizer");
});
