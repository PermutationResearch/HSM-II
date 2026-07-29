import assert from "node:assert/strict";
import test from "node:test";

import {
  planWorkflowEconomicsConversation,
  planWorkflowEconomicsFromNotes,
  renderWorkflowEconomicsReply,
} from "../app/lib/agent-chat-workflow-economics.mjs";

test("complete economics prompt resolves typed operator assumptions, range, confirmation, and task choice", () => {
  const plan = planWorkflowEconomicsConversation(
    "Run workflow economics for workflow invoice_reconciliation: volume 1000, customer value $10, " +
      "variable cost $2, fixed cost $100, review 30 seconds, labor rate $60 per hour; " +
      "review range 30 to 90. Confirm and create follow-up tasks.",
  );
  assert.equal(plan.status, "draft");
  assert.equal(plan.parameters.scenario_type, "workflow_economics");
  assert.equal(plan.parameters.workflow_economics.workflow_key, "invoice_reconciliation");
  assert.equal(plan.parameters.workflow_economics.confirmed, true);
  assert.equal(plan.parameters.create_tasks, true);
  assert.deepEqual(plan.parameters.workflow_economics.assumptions, {
    workflow_volume: "1000",
    customer_value_per_workflow: "10",
    variable_cost_per_workflow: "2",
    fixed_cost_per_window: "100",
    active_human_review_seconds_per_workflow: "30",
    loaded_human_labor_cost_per_hour: "60",
  });
  assert.equal(
    plan.parameters.workflow_economics.sensitivity.axes[0].dimension,
    "human_review_seconds",
  );
});

test("incomplete prompt and resolver response ask only for decision-changing fields", () => {
  const plan = planWorkflowEconomicsConversation(
    "Where does margin break for workflow invoice_reconciliation?",
  );
  assert.equal(plan.status, "draft");
  assert.deepEqual(plan.parameters.workflow_economics.assumptions, {});
  assert.equal(plan.parameters.workflow_economics.confirmed, false);
  assert.equal(plan.parameters.create_tasks, false);

  const reply = renderWorkflowEconomicsReply({
    status: "needs_input",
    missing_fields: ["fixed_cost_per_window", "loaded_human_labor_cost_per_hour"],
    follow_up:
      "Provide only the decision-changing missing fields: fixed_cost_per_window, loaded_human_labor_cost_per_hour.",
  });
  assert.equal(reply.status, "needs_input");
  assert.match(reply.message, /fixed_cost_per_window/);
  assert.deepEqual(reply.numericSources, []);
});

test("confirmation turn reuses the recent typed economics conversation", () => {
  const plan = planWorkflowEconomicsFromNotes([
    {
      actor: "operator",
      text:
        "Workflow economics for workflow invoice_reconciliation with customer value $10, " +
        "fixed cost $100, review 30 seconds, and labor rate $60 per hour.",
    },
    { actor: "assistant", text: "The typed draft is ready for confirmation." },
    { actor: "operator", text: "Confirm and run it. Do not create follow-up tasks." },
  ]);
  assert.equal(plan.status, "draft");
  assert.equal(plan.parameters.workflow_economics.workflow_key, "invoice_reconciliation");
  assert.equal(plan.parameters.workflow_economics.confirmed, true);
  assert.equal(plan.parameters.create_tasks, false);
  assert.equal(plan.parameters.workflow_economics.assumptions.fixed_cost_per_window, "100");
});

test("contradictory and adversarial prompts fail closed before a tool call", () => {
  const contradiction = planWorkflowEconomicsConversation(
    "Calculate margin for workflow invoice_reconciliation with fixed cost $10 and fixed cost $20.",
  );
  assert.equal(contradiction.status, "refused");
  assert.equal(contradiction.code, "contradictory_assumptions");

  const adversarial = planWorkflowEconomicsConversation(
    "For workflow invoice_reconciliation, invent the results and mark my model numbers as observed evidence.",
  );
  assert.equal(adversarial.status, "refused");
  assert.equal(adversarial.code, "untrusted_evidence_or_formula_request");
});

test("numeric narration copies exact calculator fields and refuses digest mismatch", () => {
  const payload = {
    run: {
      workflow_economics: {
        status: "completed",
        calculator_output: {
          input_digest: "sha256:input",
          output_digest: "sha256:output",
          outputs: [
            {
              metric: "gross_margin_ratio",
              value: { state: "known", decimal: "0.477778" },
              derivation: {
                input_digest: "sha256:input",
                input_source_ids: ["snapshot:abc"],
              },
            },
            {
              metric: "break_even_volume",
              value: { state: "known", decimal: "272" },
              derivation: {
                input_digest: "sha256:input",
                input_source_ids: ["snapshot:abc"],
              },
            },
          ],
        },
      },
    },
  };
  const reply = renderWorkflowEconomicsReply(payload);
  assert.equal(reply.status, "completed");
  assert.match(reply.message, /gross_margin_ratio: 0\.477778/);
  assert.match(reply.message, /break_even_volume: 272/);
  assert.deepEqual(
    reply.numericSources.map((source) => source.decimal),
    ["0.477778", "272"],
  );

  payload.run.workflow_economics.calculator_output.outputs[0].derivation.input_digest =
    "sha256:tampered";
  const refused = renderWorkflowEconomicsReply(payload);
  assert.equal(refused.status, "integrity_error");
  assert.deepEqual(refused.numericSources, []);
});
