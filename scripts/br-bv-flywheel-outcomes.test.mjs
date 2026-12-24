import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";
import test from "node:test";

import { buildDecisionEnvelope } from "./generate-br-bv-decision-envelope.mjs";

const beadId = "hsm-fixture";
const taskId = "task-fixture";
const companyId = "11111111-1111-4111-8111-111111111111";

async function project(t, points, selectionDecisionId) {
  const issue = { id: beadId, title: "Fixture task", status: "open", priority: 1 };
  const cliFixtures = {
    "br stats": { summary: {} },
    "br list": [issue],
    "br ready": [issue],
    "br blocked": [],
    "br dep": [],
    "br gate": {},
    "bv --robot-triage": { triage: { recommendations: [] } },
    "bv --robot-priority": {},
    "bv --robot-plan": {},
    "bv --robot-graph": { adjacency: { nodes: [{ id: beadId }] } },
    "bv --robot-alerts": {},
  };
  const command = t.mock.method(childProcess, "execFileSync", (tool, args) => {
    if (tool === "git") return "audit-fixture";
    const key = `${tool} ${tool === "br" ? args[2] : args[0]}`;
    assert.ok(Object.hasOwn(cliFixtures, key), `unexpected command: ${key}`);
    return JSON.stringify(cliFixtures[key]);
  });
  syncBuiltinESMExports();
  const env = {
    HSM_COMPANY_ID: companyId,
    HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID: companyId,
    HSM_CONSOLE_URL: "https://fixture.invalid",
    HSM_COMPANY_API_BEARER_TOKEN: "transport-fixture",
    HSM_BEADS_OUTBOX_EXECUTOR_TOKEN: "executor-fixture",
    HSM_BEADS_OUTBOX_EXECUTOR_PRINCIPAL_TOKEN: "worker-fixture",
    HSM_PRINCIPAL_TOKEN: "owner-fixture",
  };
  const previous = Object.fromEntries(Object.keys(env).map((key) => [key, process.env[key]]));
  Object.assign(process.env, env);
  t.after(() => {
    command.mock.restore();
    syncBuiltinESMExports();
    for (const [key, value] of Object.entries(previous)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  });
  const apiFixtures = {
    "/flywheel/recommendations": { recommendations: [] },
    "/beads/outbox": { operations: [] },
    "/flywheel/calibration-report": { points },
    "/admission-control": {
      decisions: [
        { taskId, beadId, state: "ready", identity: { taskId, beadId, selectionDecisionId } },
      ],
    },
  };
  t.mock.method(globalThis, "fetch", async (input, { headers }) => {
    const url = new URL(input);
    assert.equal(headers["x-hsm-principal-token"], "worker-fixture", "never the owner token");
    assert.equal(url.origin, env.HSM_CONSOLE_URL);
    const route = url.pathname.replace(`/api/company/companies/${companyId}`, "");
    assert.ok(Object.hasOwn(apiFixtures, route), `unexpected route: ${route}`);
    return Response.json(apiFixtures[route]);
  });
  const envelope = await buildDecisionEnvelope();
  assert.equal(envelope.decisions.length, 1);
  return { outcomes: envelope.decisions[0].outcomes, learning: envelope.lenses.learning };
}

function outcome(selectionDecisionId, state = "mature") {
  return {
    selectionDecisionId,
    taskId,
    beadId,
    outcomeState: state,
    scorable: state === "mature",
    censored: state !== "mature",
    completionOutcome: state === "mature" ? "success" : null,
  };
}

test("the observed outcome belongs to the exact selection on the operator card", async (t) => {
  const { outcomes, learning } = await project(
    t,
    [outcome("previous", "pending"), outcome("current"), outcome("other")],
    "current",
  );
  assert.equal(outcomes.selectionDecisionId, "current");
  assert.equal(outcomes.status, "observed");
  assert.equal(outcomes.completionOutcome, "success");
  assert.deepEqual(learning, [beadId]);
});

test("an unscorable selection does not substitute an older successful outcome", async (t) => {
  const { outcomes, learning } = await project(
    t,
    [outcome("previous"), outcome("current", "censored")],
    "current",
  );
  assert.equal(outcomes.selectionDecisionId, "current");
  assert.equal(outcomes.status, "not_observed");
  assert.equal(outcomes.outcomeState, "censored");
  assert.equal(outcomes.censored, true);
  assert.equal(outcomes.completionOutcome, null);
  assert.deepEqual(learning, []);
});

test("a result for another task is not evidence for the selected task", async (t) => {
  const { outcomes, learning } = await project(
    t,
    [{ ...outcome("current"), taskId: "different-task" }],
    "current",
  );
  assert.equal(outcomes.status, "not_observed");
  assert.deepEqual(learning, []);
});

test("a bead ID alone cannot identify the current selection", async (t) => {
  const { outcomes, learning } = await project(t, [outcome("previous")], null);
  assert.equal(outcomes.status, "not_observed");
  assert.deepEqual(learning, []);
});
