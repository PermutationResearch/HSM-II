import assert from "node:assert/strict";
import { fetchLogsByBlockHash, trustTier, TRUST_TIERS } from "../block-fetch.mjs";

const HASH = "0x" + "ab".repeat(32);
const OTHER = "0x" + "cd".repeat(32);
const log = (blockHash) => ({ blockHash, transactionHash: "0x1", logIndex: "0x0", address: "0xaa", topics: ["0xt"], data: "0x" });

// Happy path: pinned.
const ok = await fetchLogsByBlockHash(async (m, [f]) => { assert.equal(m, "eth_getLogs"); assert.equal(f.blockHash, HASH); return [log(HASH), log(HASH)]; }, HASH, [["0xt"]]);
assert.equal(ok.status, "ok"); assert.equal(ok.logs.length, 2); assert.equal(ok.trust, TRUST_TIERS.pinned);

// Unknown block is a distinct outcome (observed live: -32000 "unknown block").
const unknown = await fetchLogsByBlockHash(async () => { const e = new Error("unknown block"); e.code = -32000; throw e; }, HASH);
assert.equal(unknown.status, "unknown-block"); assert.deepEqual(unknown.logs, []);
const unknownByMessage = await fetchLogsByBlockHash(async () => { throw new Error("header not found"); }, HASH);
assert.equal(unknownByMessage.status, "unknown-block", "message-only providers must still be classified");

// Provider testimony made concrete: a log for a different block is rejected wholesale.
const mismatch = await fetchLogsByBlockHash(async () => [log(HASH), log(OTHER)], HASH);
assert.equal(mismatch.status, "provider-mismatch"); assert.equal(mismatch.mismatched, 1); assert.deepEqual(mismatch.logs, []);
assert.equal(mismatch.trust, TRUST_TIERS.testimony);

// Other errors propagate; they are not silently "no logs".
await assert.rejects(fetchLogsByBlockHash(async () => { throw new Error("rate limited"); }, HASH), /rate limited/);
await assert.rejects(fetchLogsByBlockHash(async () => [], "0x1234"), /32-byte/);

// Tiers.
assert.equal(trustTier({}), TRUST_TIERS.testimony);
assert.equal(trustTier({ fetchedByHash: true, allHashesMatch: true }), TRUST_TIERS.pinned);
assert.equal(trustTier({ fetchedByHash: true, allHashesMatch: false }), TRUST_TIERS.testimony);
assert.equal(trustTier({ headerVerified: true }), TRUST_TIERS.verified);

console.log("block-fetch: hash-pinned fetch, unknown-block classification, provider-mismatch rejection, trust tiers passed");
