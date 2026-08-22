// Behavior test for the beads_viewer (bv) evidence wiring: robot-plan surfaced
// in the persona sidecar dependency status. Skips cleanly when bv is absent so
// CI without the binary still passes.
// Run with: node --disable-warning=ExperimentalWarning --experimental-strip-types --test <this file>
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { collectPersonaSidecarDependencyStatus } from "../../../scripts/company-os-persona-sidecar-dependencies.mjs";

const bvProbe = spawnSync("bv", ["-version"], { encoding: "utf8" });
const bvAvailable = bvProbe.status === 0;
const skip = bvAvailable ? false : "bv binary not available; live beads_viewer path not exercised";

test("sidecar status exposes bv robot-next, robot-triage, and robot-plan", { skip }, () => {
  const status = collectPersonaSidecarDependencyStatus();
  const bv = status.dependencies.find((dependency) => dependency.source === "beads_viewer");
  assert.ok(bv, "beads_viewer dependency present");
  assert.equal(bv.installed, true);
  // All three robot surfaces the bead requires must be probed.
  assert.ok([true, false].includes(bv.robot_next_available));
  assert.ok([true, false].includes(bv.robot_triage_available));
  assert.ok([true, false].includes(bv.robot_plan_available));
  if (bv.robot_plan_available) {
    assert.ok(Array.isArray(bv.robot_plan?.plan?.tracks), "robot-plan yields execution tracks");
  }
});
