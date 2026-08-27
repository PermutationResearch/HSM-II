import assert from "node:assert/strict";
import test from "node:test";

import { hostBoundRuntimeModel } from "../app/lib/host-bound-runtime-model.mjs";

test("Company Runtime preserves the immutable binding model identity", () => {
  assert.equal(
    hostBoundRuntimeModel({ effective_model: "openrouter/stealth/ox-alpha" }),
    "openrouter/stealth/ox-alpha",
  );
});
