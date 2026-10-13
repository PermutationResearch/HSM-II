import assert from "node:assert/strict";
import { probeCapabilities, readWatermarks, canonicality, confirmedByDepth } from "../finality.mjs";

const hex = (n) => "0x" + n.toString(16);
const block = (n) => ({ number: hex(n), hash: "0x" + String(n).padStart(64, "0"), parentHash: "0x" + String(n - 1).padStart(64, "0"), timestamp: hex(1_756_000_000 + n) });

// A provider that serves both tags and by-hash logs.
const full = async (method, params) => {
  if (method === "eth_getBlockByNumber") return { latest: block(1000), safe: block(940), finalized: block(900) }[params[0]] ?? null;
  if (method === "eth_getLogs") { assert.ok(params[0].blockHash, "capability probe must query by blockHash"); return []; }
  throw new Error("unsupported");
};
const caps = await probeCapabilities(full);
assert.deepEqual([caps.safe_tag, caps.finalized_tag, caps.logs_by_block_hash], [true, true, true]);
assert.equal(caps.evidence.safe.number, 940);

const wm = await readWatermarks(full, caps);
assert.equal(canonicality(899, wm), "finalized");
assert.equal(canonicality(900, wm), "finalized", "the finalized head itself is finalized");
assert.equal(canonicality(901, wm), "safe");
assert.equal(canonicality(940, wm), "safe");
assert.equal(canonicality(941, wm), "unconfirmed");
assert.equal(canonicality("garbage", wm), "unconfirmed");

// Acceptance test 10 (capability honesty): a provider that rejects the tags
// must downgrade the claim, not fabricate "safe"/"finalized".
const degraded = async (method, params) => {
  if (method === "eth_getBlockByNumber") {
    if (params[0] === "latest") return block(1000);
    throw new Error("unknown block tag");
  }
  if (method === "eth_getLogs") throw new Error("blockHash filter not supported");
  throw new Error("unsupported");
};
const weak = await probeCapabilities(degraded);
assert.deepEqual([weak.safe_tag, weak.finalized_tag, weak.logs_by_block_hash], [false, false, false]);
const weakWm = await readWatermarks(degraded, weak);
assert.equal(weakWm.safe, null);
assert.equal(weakWm.finalized, null);
assert.equal(canonicality(1, weakWm), "unconfirmed", "without served tags nothing may be called safe or finalized");

// Depth policy is a named heuristic, never "finalized".
assert.equal(confirmedByDepth(900, 1000, 64), "confirmed_64");
assert.equal(confirmedByDepth(990, 1000, 64), "unconfirmed");
assert.equal(confirmedByDepth(900, undefined, 64), null);
assert.doesNotMatch(String(confirmedByDepth(1, 1000, 64)), /final/, "a depth heuristic must not spell 'finalized'");

console.log("finality: capability probe, watermarks, canonicality classification, and honest downgrade passed");
