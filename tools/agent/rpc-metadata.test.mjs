// OMP 19.9.0 get_state. No generations, credentials or real profiles needed.
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./chat-bench.mjs";
import { rpc } from "./rpc-client.mjs";

async function open(t, config) {
  const l = await lab(t, []);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify(config(l.url)));
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  return c;
}

test("RPC returns empty presets and null boundaries for an unknown model window", async (t) => {
  const c = await open(t, () => ({}));
  const state = await c.data("get_state");
  assert.deepEqual(state.modelPresets, { names: [], active: null });
  assert.equal(state.compactionBoundaries, null);
  assert.equal(await c.close(), 0, c.errors());
});

test("RPC resolves the selected preset and measures compaction against the actual window", async (t) => {
  const c = await open(t, () => ({
    models: { m: { model: "m", context: 128000 } },
    compaction: { threshold_percent: 75 },
    modelPresets: {
      zeta: { modelRoles: { default: "m" } },
      alpha: { modelRoles: { default: "m" } },
    },
    modelPreset: "alpha",
  }));
  const state = await c.data("get_state");
  assert.deepEqual(state.modelPresets, { names: ["alpha", "zeta"], active: "alpha" });
  assert.equal(state.contextUsage.contextWindow, 128000);
  assert.deepEqual(state.compactionBoundaries, { thresholdPercent: 75, speculationPercent: null });
  await c.data("set_auto_compaction", { enabled: false });
  const off = await c.data("get_state");
  assert.equal(off.autoCompactionEnabled, false);
  assert.equal(off.compactionBoundaries, null);
  assert.deepEqual(off.modelPresets, state.modelPresets);
  assert.equal(await c.close(), 0, c.errors());
});

test("RPC reports the remote look-ahead trigger for eligible providers only", async (t) => {
  const c = await open(t, (url) => ({
    providers: { fixture: { url, api: "responses", remote_compaction: true } },
    models: { m: { model: "fixture/m", context: 100000 } },
    compaction: { threshold_tokens: 62500, async_enabled: true, method_order: ["remote", "soft"] },
  }));
  const state = await c.data("get_state");
  assert.deepEqual(state.modelPresets, { names: [], active: null });
  assert.deepEqual(state.compactionBoundaries, { thresholdPercent: 62.5, speculationPercent: 50 });
  assert.equal(await c.close(), 0, c.errors());
});
