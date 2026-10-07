import test from "node:test";
import assert from "node:assert/strict";

import {
  executionProfileReceiptMeta,
  resolveProfileDispatchFromRequest,
} from "../app/lib/execution-profiles-server.ts";
import { serializeExecutionProfileCookie } from "../app/lib/execution-profiles.ts";

// What the Rust `list_backends()` registry serves.
const LIVE_REGISTRY = {
  backends: [
    { id: "hsm_native_worker", label: "HSM native worker", available: true },
    { id: "rlm_repl", label: "RLM REPL", available: true },
    { id: "remote_daemon", label: "Remote hsm-daemon (retired)", available: false },
  ],
};

function profileCookie(profileId) {
  return `hsm_execution_profile=${encodeURIComponent(serializeExecutionProfileCookie(profileId))}`;
}

/** Stub the Company OS API; `null` makes the runtime unreachable. */
function withRuntime(registry, run) {
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (input) => {
    if (registry === null) throw new TypeError("fetch failed");
    const path = new URL(String(input instanceof Request ? input.url : input)).pathname;
    if (path === "/api/company/health") return Response.json({ ok: true });
    if (path === "/api/company/execution/registry") return Response.json(registry);
    return new Response("not found", { status: 404 });
  };
  return run().finally(() => {
    globalThis.fetch = realFetch;
  });
}

test("a selected deep_code profile dispatches to RLM when the runtime lists it", async () => {
  await withRuntime(LIVE_REGISTRY, async () => {
    const d = await resolveProfileDispatchFromRequest({
      cookieHeader: profileCookie("deep_code"),
      fallbackBackend: "hsm_native_worker",
    });
    assert.equal(d.profileId, "deep_code", "the operator's choice must reach dispatch");
    assert.equal(d.resolvedLane, "RLM REPL");
    assert.equal(d.workerBackend, "rlm_repl");
    assert.equal(d.blocked, undefined);
  });
});

test("deep_code falls back through Auto and says why when the runtime is unreachable", async () => {
  await withRuntime(null, async () => {
    const d = await resolveProfileDispatchFromRequest({
      cookieHeader: profileCookie("deep_code"),
      fallbackBackend: "hsm_native_worker",
    });
    assert.equal(d.profileId, "auto");
    assert.equal(d.resolvedLane, "Native ReAct");
    assert.match(d.blocked ?? "", /Connect the deep-code runner/);
  });
});

test("Auto on the native worker reports nothing blocked", async () => {
  await withRuntime(LIVE_REGISTRY, async () => {
    const d = await resolveProfileDispatchFromRequest({
      cookieHeader: null,
      fallbackBackend: "hsm_native_worker",
    });
    assert.equal(d.profileId, "auto");
    assert.equal(d.resolvedLane, "Native ReAct");
    assert.equal(d.blocked, undefined, "no harness-offline warning on a normal turn");
  });
});

test("run receipts carry no retired harness preference", async () => {
  await withRuntime(LIVE_REGISTRY, async () => {
    const d = await resolveProfileDispatchFromRequest({
      cookieHeader: profileCookie("claude_lane"),
      fallbackBackend: "hsm_native_worker",
    });
    const meta = executionProfileReceiptMeta(d, d.tier, null);
    assert.equal(meta.execution_profile, "auto");
    assert.match(meta.execution_profile_blocked ?? "", /legacy harness cannot own Company execution/);
    assert.equal("prefer_harness_canonical" in meta, false);
  });
});
