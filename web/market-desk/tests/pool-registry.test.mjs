import assert from "node:assert/strict";
import { verifyPoolIdentity, PoolRegistry, SUPPORTED_POOL_FACTORIES } from "../pool-registry.mjs";

const address = `0x${"11".repeat(20)}`;
const token0 = `0x${"22".repeat(20)}`;
const token1 = `0x${"33".repeat(20)}`;
const blockHash = `0x${"aa".repeat(32)}`;
const addressWord = value => `0x${value.slice(2).padStart(64, "0")}`;
const intWord = value => `0x${BigInt(value).toString(16).padStart(64, "0")}`;
const factories = SUPPORTED_POOL_FACTORIES[4663];
const base = { chainId: 4663, address, protocol: "v2", blockNumber: 100, blockHash };
function fixture({ family = "v2", factory, member = address, overrides = {}, reorg = false, failure = false } = {}) {
  factory ||= factories.find(entry => entry.family === family).address;
  const calls = [];
  let headers = 0;
  const rpc = async (method, params) => {
    calls.push({ method, params });
    if (failure) throw new Error("RPC timeout");
    if (method === "eth_chainId") return "0x1237";
    if (method === "eth_getBlockByNumber") return { number: "0x64", hash: ++headers > 1 && reorg ? `0x${"bb".repeat(32)}` : blockHash };
    assert.equal(method, "eth_call");
    assert.equal(params[1], "0x64", "every identity call must use the same explicit block");
    const selector = params[0].data.slice(0, 10);
    if (Object.hasOwn(overrides, selector)) return overrides[selector];
    return ({ "0xc45a0155": addressWord(factory), "0x0dfe1681": addressWord(token0), "0xd21220a7": addressWord(token1), "0xddca3f43": intWord(3000), "0xd0c93a7c": intWord(60) })[selector] || addressWord(member);
  };
  return { rpc, calls, factory };
}

for (const family of ["v2", "v3", "pancake", "extended", "slipstream"]) {
  const mock = fixture({ family });
  const result = await verifyPoolIdentity({ ...base, protocol: family === "v2" ? "v2" : "v3", rpc: mock.rpc });
  assert.equal(result.verified, true, `${family} canonical membership should verify`);
  assert.equal(result.pool.family, family);
  assert.equal(result.pool.token0, token0);
  assert.equal(result.pool.token1, token1);
  assert.equal(result.pool.proof.blockHash, blockHash);
  assert.equal(result.pool.proof.blockNumber, 100);
  const lookup = mock.calls.find(call => call.method === "eth_call" && call.params[0].to === mock.factory);
  assert.ok(lookup, "verification must include factory reverse lookup");
  assert.equal(lookup.params[0].data.slice(0, 10), family === "v2" ? "0xe6a43905" : family === "slipstream" ? "0x28af8d0b" : "0x1698ee82");
  if (family !== "v2") assert.equal(BigInt(`0x${lookup.params[0].data.slice(-64)}`), family === "slipstream" ? 60n : 3000n);
}

for (const [name, options, request, reason] of [
  ["counterfeit claiming canonical factory", { member: token0 }, {}, "membership_mismatch"],
  ["unsupported factory", { factory: token0 }, {}, "unsupported_factory"],
  ["wrong event family", { family: "v3" }, {}, "protocol_mismatch"],
  ["identical currencies", { overrides: { "0xd21220a7": addressWord(token0) } }, {}, "invalid_tokens"],
  ["zero currency", { overrides: { "0x0dfe1681": intWord(0) } }, {}, "invalid_tokens"],
  ["malformed address padding", { overrides: { "0xc45a0155": `0x1${"0".repeat(63)}` } }, {}, "malformed_identity"],
  ["short ABI response", { overrides: { "0xc45a0155": "0x1234" } }, {}, "malformed_identity"],
  ["conflicting previous metadata", {}, { expectedTokens: { token0: token1, token1: token0 } }, "token_mismatch"],
  ["out of range fee", { family: "v3", overrides: { "0xddca3f43": intWord(1000001) } }, { protocol: "v3" }, "invalid_parameters"],
  ["negative tick spacing", { family: "slipstream", overrides: { "0xd0c93a7c": `0x${"f".repeat(64)}` } }, { protocol: "v3" }, "invalid_parameters"],
  ["wrong chain", {}, { chainId: 1 }, "unsupported_chain"],
  ["missing block hash", {}, { blockHash: null }, "invalid_snapshot"],
  ["moving block tag", {}, { blockNumber: "latest" }, "invalid_snapshot"],
]) {
  const result = await verifyPoolIdentity({ ...base, ...request, rpc: fixture(options).rpc });
  assert.equal(result.verified, false, name);
  assert.equal(result.reason, reason, name);
  assert.equal(result.retryable, false, name);
}

const failed = await verifyPoolIdentity({ ...base, rpc: fixture({ failure: true }).rpc });
assert.equal(failed.verified, false);
assert.equal(failed.retryable, true, "RPC failure must remain retryable");
assert.equal(failed.reason, "rpc_unavailable");
const reorged = await verifyPoolIdentity({ ...base, rpc: fixture({ reorg: true }).rpc });
assert.equal(reorged.verified, false);
assert.equal(reorged.reason, "snapshot_changed");
assert.equal(reorged.retryable, true);
const wrongRpc = fixture();
const chainMismatch = await verifyPoolIdentity({ ...base, rpc: (method, params) => method === "eth_chainId" ? "0x1" : wrongRpc.rpc(method, params) });
assert.equal(chainMismatch.reason, "chain_mismatch");

const registry = new PoolRegistry();
const mock = fixture();
const verified = await registry.verify({ ...base, rpc: mock.rpc });
assert.equal(verified.verified, true);
const count = mock.calls.length;
assert.equal((await registry.verify({ ...base, rpc: mock.rpc })).verified, true);
assert.equal(mock.calls.length, count, "same immutable snapshot can reuse proof");
const persisted = JSON.parse(JSON.stringify(registry.snapshot()));
const restored = new PoolRegistry({ records: persisted });
assert.equal(restored.snapshot().length, 1, "restored metadata remains available as an untrusted hint");
assert.equal((await restored.verify({ ...base, rpc: fixture({ failure: true }).rpc })).verified, false, "persisted claimed proofs must not bypass RPC verification");
const failedRegistry = new PoolRegistry();
await failedRegistry.verify({ ...base, rpc: fixture({ failure: true }).rpc });
assert.equal((await failedRegistry.verify({ ...base, rpc: fixture().rpc })).verified, true, "transient failure must not poison pool cache");
const changed = await registry.verify({ ...base, blockHash: `0x${"bb".repeat(32)}`, rpc: fixture().rpc });
assert.equal(changed.verified, false, "a changed block hash cannot reuse cached certification");

const bulkRegistry = new PoolRegistry();
const bulkMock = fixture();
const batches = [];
const bulkRequest = { ...base, pools: [{ address, protocol: "v2" }, { address: token0, protocol: "v2" }], rpc: bulkMock.rpc,
  rpcBatch: async calls => { batches.push(calls); return Promise.all(calls.map(({ method, params }) => bulkMock.rpc(method, params))); } };
const bulk = await bulkRegistry.verifyMany(bulkRequest);
assert.equal(bulk[0].verified, true);
assert.equal(bulk[1].reason, "membership_mismatch");
assert.equal(bulkMock.calls.filter(call => call.method === "eth_chainId").length, 1, "one chain boundary serves all pools in the same preparation");
assert.equal(bulkMock.calls.filter(call => call.method === "eth_getBlockByNumber").length, 2, "all pool probes share one before/after canonical hash bracket");
assert.equal(batches.length, 2, "V2 identities then factory membership need only two HTTP batches");
assert.equal(batches[0].length, 6);
const bulkReorgRegistry = new PoolRegistry();
const bulkReorg = await bulkReorgRegistry.verifyMany({ ...bulkRequest, rpc: fixture({ reorg: true }).rpc, rpcBatch: null });
assert.ok(bulkReorg.every(result => !result.verified && result.retryable));
assert.equal(bulkReorgRegistry.snapshot().length, 0, "failed final boundary must not cache any bulk proof");
const bulkFailure = await new PoolRegistry().verifyMany({ ...bulkRequest, rpc: fixture().rpc,
  rpcBatch: async calls => calls.map(() => new Error("temporary state unavailable")) });
assert.ok(bulkFailure.every(result => result.reason === "rpc_unavailable" && result.retryable));
const mixedFailure = await new PoolRegistry().verifyMany({ ...bulkRequest, rpc: fixture().rpc,
  rpcBatch: async calls => Promise.all(calls.map(({ method, params }) => params[0].to === token0 ? new Error("unavailable second pool") : fixture().rpc(method, params))) });
assert.equal(mixedFailure[0].verified, true, "one reverted identity must not discard another pool's valid proof");
assert.equal(mixedFailure[1].retryable, true);
const cleared = new PoolRegistry();
let release;
const pause = new Promise(resolve => { release = resolve; });
const held = fixture();
const slow = { ...base, rpc: async (method, params) => { await pause; return held.rpc(method, params); } };
const original = cleared.verify(slow), concurrent = cleared.verify(slow);
cleared.clear();
release();
assert.ok((await Promise.all([original, concurrent])).every(result => !result.verified && result.retryable), "reorg invalidation must reach every waiter on an in-flight proof");
assert.equal(cleared.snapshot().length, 0);
console.log("pool-registry: canonical membership, pinned identity, counterfeit rejection, RPC retry and restore checks passed");
