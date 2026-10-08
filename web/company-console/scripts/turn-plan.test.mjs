import test from "node:test";
import assert from "node:assert/strict";

import { planOperatorTurn } from "../app/lib/turn-plan.ts";

function plan(signals, extra = {}) {
  return planOperatorTurn({
    signals: {
      chitchat: false,
      capabilityOnly: false,
      execution: false,
      quickTool: false,
      actionable: false,
      repoOrTech: false,
      coding: false,
      ...signals,
    },
    hasChatBackend: true,
    provider: "company_os",
    model: "runtime_session",
    workerBackend: "hsm_native_worker",
    workMode: "direct_answer",
    contextBudget: {
      maxContextChars: 1000,
      maxToolCalls: 1,
      maxEvidenceItems: 1,
      requireEvidenceArtifact: false,
    },
    artifactSchema: {},
    cheapGrader: {},
    promotionGate: {},
    ...extra,
  });
}

test("worker turns dispatch directly to the runtime", () => {
  const p = plan({ execution: true });
  assert.equal(p.lane, "worker_full");
  assert.equal(p.harness_mode, "direct_execute_fallback");
});

test("chat turns have no harness mode", () => {
  const p = plan({ chitchat: true });
  assert.equal(p.lane, "chat");
  assert.equal(p.harness_mode, "none");
});

test("a stale harness preference cannot select the retired canonical_run", () => {
  const p = plan({ execution: true }, { harnessCanonicalPreferred: true });
  assert.equal(p.harness_mode, "direct_execute_fallback");
});
