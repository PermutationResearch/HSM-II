import test from "node:test";
import assert from "node:assert/strict";

import {
  DEFAULT_EXECUTION_PROFILE,
  normalizeExecutionProfileId,
  parseExecutionProfileCookie,
  previewAutoLaneLabel,
  profileAvailability,
  registryRow,
  resolveAutoExecutionLane,
  resolveExecutionProfileDispatch,
  serializeExecutionProfileCookie,
} from "../app/lib/execution-profiles.ts";

const harnessUp = [{ id: "claude_harness", available: true }];
const harnessDown = [{ id: "claude_harness", available: false }];
const rlmUp = [{ id: "rlm_repl", available: true }];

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
  assert.equal(previewAutoLaneLabel(harnessUp), "Harness /run");
  assert.equal(previewAutoLaneLabel(rlmUp), "RLM REPL");
  assert.equal(previewAutoLaneLabel([]), "Native ReAct");
});

test("auto picks harness /run when healthy and canonical preferred", () => {
  const d = resolveAutoExecutionLane({
    registry: harnessUp,
    fallbackBackend: "hsm_native_worker",
    harnessHealthy: true,
    executorHealthy: false,
    ralphIterationsFromPower: 0,
    canonicalRunPreferred: true,
  });
  assert.equal(d.resolvedLane, "Harness /run");
  assert.equal(d.preferHarnessCanonical, true);
});

test("auto falls back to native when harness down", () => {
  const d = resolveAutoExecutionLane({
    registry: harnessDown,
    fallbackBackend: "hsm_native_worker",
    harnessHealthy: false,
    executorHealthy: false,
    ralphIterationsFromPower: 0,
    canonicalRunPreferred: true,
  });
  assert.equal(d.resolvedLane, "Native ReAct");
  assert.match(d.blocked ?? "", /Harness offline/i);
});

test("auto uses RLM when executor healthy and fallback is rlm", () => {
  const d = resolveAutoExecutionLane({
    registry: rlmUp,
    fallbackBackend: "rlm_repl",
    harnessHealthy: false,
    executorHealthy: true,
    ralphIterationsFromPower: 0,
    canonicalRunPreferred: true,
  });
  assert.equal(d.resolvedLane, "RLM REPL");
  assert.equal(d.workerBackend, "rlm_repl");
});

test("claude_lane profile requires harness in registry", () => {
  const ok = profileAvailability(
    { id: "claude_lane", requiresBackend: "claude_harness" },
    harnessUp,
  );
  const bad = profileAvailability(
    { id: "claude_lane", requiresBackend: "claude_harness" },
    harnessDown,
  );
  assert.equal(ok.ok, true);
  assert.equal(bad.ok, false);
});

test("resolveExecutionProfileDispatch honors explicit claude_lane", () => {
  const d = resolveExecutionProfileDispatch({
    profileId: "claude_lane",
    tier: "team_lead",
    registry: harnessUp,
    fallbackBackend: "hsm_native_worker",
    harnessHealthy: true,
    canonicalRunPreferred: true,
  });
  assert.equal(d.resolvedLane, "Harness /run");
  assert.equal(d.preferHarnessCanonical, true);
});

test("unavailable deep_code falls back via auto resolver", () => {
  const d = resolveExecutionProfileDispatch({
    profileId: "deep_code",
    tier: "team_lead",
    registry: harnessDown,
    fallbackBackend: "hsm_native_worker",
    harnessHealthy: false,
    executorHealthy: false,
    canonicalRunPreferred: true,
  });
  assert.equal(d.profileId, "auto");
  assert.equal(d.resolvedLane, "Native ReAct");
});

test("registryRow helper", () => {
  assert.equal(registryRow(harnessUp, "claude_harness"), true);
  assert.equal(registryRow(harnessDown, "claude_harness"), false);
});
