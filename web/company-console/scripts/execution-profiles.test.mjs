import test from "node:test";
import assert from "node:assert/strict";

import {
  DEFAULT_EXECUTION_PROFILE,
  normalizeExecutionProfileId,
  parseExecutionProfileCookie,
  previewAutoLaneLabel,
  profileAvailability,
  profileById,
  registryRow,
  resolveAutoExecutionLane,
  resolveExecutionProfileDispatch,
  serializeExecutionProfileCookie,
} from "../app/lib/execution-profiles.ts";

// The Rust registry (`list_backends`) no longer lists claude_harness. This row
// stands in for a stale or hand-crafted registry that still claims it.
const staleHarnessRow = [{ id: "claude_harness", available: true }];
const rlmUp = [{ id: "rlm_repl", available: true }];
const rlmDown = [{ id: "rlm_repl", available: false }];

test("default profile is auto", () => {
  assert.equal(DEFAULT_EXECUTION_PROFILE, "auto");
  assert.equal(normalizeExecutionProfileId("bogus"), "auto");
  assert.equal(normalizeExecutionProfileId("deep_code"), "deep_code");
});

test("parseExecutionProfileCookie round-trips profile id", () => {
  const payload = encodeURIComponent(serializeExecutionProfileCookie("claude_lane"));
  const cookie = `hsm_execution_profile=${payload}; other=x`;
  assert.equal(parseExecutionProfileCookie(cookie), "claude_lane");
  assert.equal(parseExecutionProfileCookie(null), "auto");
});

test("previewAutoLaneLabel follows registry", () => {
  assert.equal(previewAutoLaneLabel(rlmUp), "RLM REPL");
  assert.equal(previewAutoLaneLabel([]), "Native ReAct");
});

test("previewAutoLaneLabel never previews the retired harness", () => {
  assert.equal(previewAutoLaneLabel(staleHarnessRow), "Native ReAct");
});

test("auto uses native without a warning when native is the preferred runner", () => {
  const d = resolveAutoExecutionLane({
    registry: [],
    fallbackBackend: "hsm_native_worker",
    executorHealthy: false,
    ralphIterationsFromPower: 0,
  });
  assert.equal(d.resolvedLane, "Native ReAct");
  assert.equal(d.workerBackend, "hsm_native_worker");
  assert.equal(d.blocked, undefined);
});

test("auto says RLM was unavailable when it had to fall back to native", () => {
  const d = resolveAutoExecutionLane({
    registry: rlmDown,
    fallbackBackend: "rlm_repl",
    executorHealthy: false,
    ralphIterationsFromPower: 0,
  });
  assert.equal(d.resolvedLane, "Native ReAct");
  assert.equal(d.blocked, "RLM REPL unavailable — using native worker");
});

test("auto uses RLM when executor healthy and fallback is rlm", () => {
  const d = resolveAutoExecutionLane({
    registry: [],
    fallbackBackend: "rlm_repl",
    executorHealthy: true,
    ralphIterationsFromPower: 0,
  });
  assert.equal(d.resolvedLane, "RLM REPL");
  assert.equal(d.workerBackend, "rlm_repl");
  assert.equal(d.blocked, undefined);
});

test("auto honors Ralph iterations from power mode", () => {
  const d = resolveAutoExecutionLane({
    registry: [],
    fallbackBackend: "rlm_repl",
    executorHealthy: true,
    ralphIterationsFromPower: 9,
  });
  assert.equal(d.resolvedLane, "Ralph ×5");
  assert.equal(d.ralphIterations, 5);
  assert.equal(d.workerBackend, "hsm_native_worker");
});

test("a stale claude_harness row cannot route Auto to the retired harness", () => {
  const d = resolveExecutionProfileDispatch({
    profileId: "auto",
    tier: "operator",
    registry: staleHarnessRow,
    fallbackBackend: "hsm_native_worker",
  });
  assert.equal(d.resolvedLane, "Native ReAct", "Auto must not pick Harness /run");
  assert.equal(d.workerBackend, "hsm_native_worker");
});

test("claude_lane stays unavailable even if the registry claims a harness", () => {
  const avail = profileAvailability(profileById("claude_lane"), staleHarnessRow);
  assert.equal(avail.ok, false);
  assert.match(avail.reason ?? "", /legacy harness cannot own Company execution/);
});

test("a saved claude_lane profile resolves through Auto", () => {
  for (const registry of [[], staleHarnessRow]) {
    const d = resolveExecutionProfileDispatch({
      profileId: "claude_lane",
      tier: "team_lead",
      registry,
      fallbackBackend: "hsm_native_worker",
    });
    assert.equal(d.profileId, "auto", `registry=${JSON.stringify(registry)}`);
    assert.equal(d.resolvedLane, "Native ReAct", `registry=${JSON.stringify(registry)}`);
    assert.match(d.blocked ?? "", /legacy harness cannot own Company execution/);
  }
});

test("unavailable deep_code falls back via auto resolver", () => {
  const d = resolveExecutionProfileDispatch({
    profileId: "deep_code",
    tier: "team_lead",
    registry: rlmDown,
    fallbackBackend: "hsm_native_worker",
    executorHealthy: false,
  });
  assert.equal(d.profileId, "auto");
  assert.equal(d.resolvedLane, "Native ReAct");
  assert.match(d.blocked ?? "", /Connect the deep-code runner/);
});

test("available deep_code dispatches to RLM", () => {
  const d = resolveExecutionProfileDispatch({
    profileId: "deep_code",
    tier: "team_lead",
    registry: rlmUp,
    fallbackBackend: "hsm_native_worker",
  });
  assert.equal(d.profileId, "deep_code");
  assert.equal(d.resolvedLane, "RLM REPL");
  assert.equal(d.workerBackend, "rlm_repl");
});

test("registryRow helper", () => {
  assert.equal(registryRow(rlmUp, "rlm_repl"), true);
  assert.equal(registryRow(rlmDown, "rlm_repl"), false);
  assert.equal(registryRow([], "rlm_repl"), false);
});
