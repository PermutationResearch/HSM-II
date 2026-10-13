import assert from "node:assert/strict";
import { prepareVerifiedBlock, walletSettlementVerified } from "../verified-ingestion.mjs";
import { TRANSFER_TOPIC, V2_SWAP_TOPIC, V3_SWAP_TOPIC, CL_SWAP_EXTENDED_TOPIC, V4_SWAP_TOPIC, V4_POOL_MANAGER } from "../swap-legs.mjs";
const addr = byte => `0x${byte.repeat(40)}`;
const hash = byte => `0x${byte.repeat(64)}`;
const pool = addr("1"), token = addr("2"), quote = addr("3"), wallet = addr("4"), other = addr("5");
const tx = hash("a"), blockHash = hash("b"), poolId = hash("c");
const header = { number: "0x64", hash: blockHash };
const word = value => `0x${BigInt(value).toString(16).padStart(64, "0")}`;
const indexed = value => `0x${value.slice(2).padStart(64, "0")}`;
const log = (address, topics, data = "0x", extra = {}) => ({ address, topics, data, transactionHash: tx, blockNumber: "0x64", blockHash, logIndex: "0x0", ...extra });
const swap = log(pool, [V2_SWAP_TOPIC]);
const transfer = (address, from, to, amount, index = "0x1") => log(address, [TRANSFER_TOPIC, indexed(from), indexed(to)], word(amount), { logIndex: index });
const transfers = [transfer(token, pool, wallet, 100), transfer(quote, wallet, pool, 50, "0x2")];
const proof = { address: pool, token0: token, token1: quote, protocol: "v2", proof: { chainId: 4663, blockNumber: 100, blockHash } };
const calls = [];
const registry = { verify: async request => { calls.push(request); return { verified: true, pool: proof }; } };
const metadataCalls = [];
const resolveMetadata = async (addresses, snapshot) => { metadataCalls.push({ addresses, snapshot }); return new Map(addresses.map(address => [address, { decimals: 18, resolved: true }])); };
const rpc = async method => method === "eth_chainId" ? "0x1237" : header;
const base = { rpc, chainId: 4663, header, transferLogs: transfers, swapLogs: [swap], registry, resolveMetadata };

const result = await prepareVerifiedBlock(base);
assert.equal(result.swapLogs.length, 1);
assert.equal(result.projectionComplete, true);
assert.deepEqual([...result.tokenMetadata.keys()].sort(), [token, quote]);
assert.equal(result.poolProofs.get(pool).proof.blockHash, blockHash);
assert.equal(calls[0].blockNumber, 100);
assert.equal(calls[0].blockHash, blockHash);
assert.deepEqual(metadataCalls[0].snapshot, header);

for (const topic of [V3_SWAP_TOPIC, CL_SWAP_EXTENDED_TOPIC]) {
  await prepareVerifiedBlock({ ...base, swapLogs: [log(pool, [topic])] });
  assert.equal(calls.at(-1).protocol, "v3");
}
for (const field of ["swapLogs", "transferLogs"]) {
  await assert.rejects(prepareVerifiedBlock({ ...base, [field]: [{ ...base[field][0], blockHash: hash("d") }] }), /snapshot/i);
  await assert.rejects(prepareVerifiedBlock({ ...base, [field]: [{ ...base[field][0], blockNumber: "0x65" }] }), /snapshot/i);
  await assert.rejects(prepareVerifiedBlock({ ...base, [field]: [{ ...base[field][0], removed: true }] }), /snapshot/i);
}
const unsupported = await prepareVerifiedBlock({ ...base, registry: { verify: async () => ({ verified: false, retryable: false, reason: "unsupported_factory" }) } });
assert.equal(unsupported.swapLogs.length, 0);
assert.equal(unsupported.excludedPools.length, 1);
assert.equal(unsupported.projectionComplete, true, "known unsupported scope is separate from fetch failure");
assert.equal(unsupported.tokenMetadata.size, 0);
const unavailable = await prepareVerifiedBlock({ ...base, registry: { verify: async () => ({ verified: false, retryable: true, reason: "rpc_unavailable" }) } });
assert.equal(unavailable.projectionComplete, false);
assert.equal(unavailable.unresolvedPools.length, 1);
assert.equal(unavailable.swapLogs.length, 0);
const missing = await prepareVerifiedBlock({ ...base, resolveMetadata: async () => new Map([[token, { decimals: 37, resolved: true }], [quote, { decimals: 6, resolved: false }]]) });
assert.equal(missing.projectionComplete, false);
assert.equal(missing.tokenMetadata.size, 0);
assert.deepEqual(missing.unresolvedTokens.sort(), [token, quote]);
const failedMetadata = await prepareVerifiedBlock({ ...base, resolveMetadata: async () => { throw new Error("timeout"); } });
assert.equal(failedMetadata.projectionComplete, false);
const outside = transfer(other, wallet, pool, 20);
outside.transactionHash = hash("e");
await prepareVerifiedBlock({ ...base, transferLogs: [...transfers, outside] });
assert.deepEqual(metadataCalls.at(-1).addresses.sort(), [token, quote], "unrelated transfers must not expand metadata probes");
await prepareVerifiedBlock({ ...base, transferLogs: [...transfers, transfer(other, wallet, pool, 20, "0x3")] });
assert.deepEqual(metadataCalls.at(-1).addresses.sort(), [token, quote], "V2/V3 pool currencies already identify needed metadata; unrelated same-transaction transfers must not trigger probes");
await assert.rejects(prepareVerifiedBlock({ ...base, rpc: async method => method === "eth_chainId" ? "0x1237" : { ...header, hash: hash("f") } }), /snapshot/i);
await assert.rejects(prepareVerifiedBlock({ ...base, rpc: async () => "0x1" }), /chain/i);

const v4 = log(V4_POOL_MANAGER, [V4_SWAP_TOPIC, poolId, indexed(wallet)]);
const v4Result = await prepareVerifiedBlock({ ...base, swapLogs: [v4] });
assert.equal(v4Result.swapLogs.length, 1);
assert.equal(v4Result.poolProofs.get(`${V4_POOL_MANAGER}:${poolId}`).proof.basis, "canonical_v4_manager");
await prepareVerifiedBlock({ ...base, swapLogs: [v4], transferLogs: [...transfers, transfer(other, wallet, pool, 20, "0x3")] });
assert.deepEqual(metadataCalls.at(-1).addresses.sort(), [token, quote, other], "V4 keeps wrapped/routed settlement currencies until independently identified");
let bulkCalls = 0;
const suppliedBatch = async () => [];
const batchPrepared = await prepareVerifiedBlock({ ...base, rpcBatch: suppliedBatch, registry: { verifyMany: async request => {
  bulkCalls++;
  assert.equal(request.rpcBatch, suppliedBatch);
  assert.equal(request.blockHash, blockHash);
  return request.pools.map(() => ({ verified: true, pool: proof }));
} } });
assert.equal(bulkCalls, 1);
assert.equal(batchPrepared.swapLogs.length, 1);
for (const counterfeit of [{ ...v4, address: other }, { ...v4, topics: [V4_SWAP_TOPIC, "0x1234"] }]) {
  const excluded = await prepareVerifiedBlock({ ...base, swapLogs: [counterfeit] });
  assert.equal(excluded.swapLogs.length, 0);
  assert.equal(excluded.excludedPools.length, 1);
}

const fill = { wallet, wallet_source: "tx-sender", tx, block: 100, token, quote_token: quote, amount_raw: "100", quote_amount_raw: "50", side: "buy", flags: [] };
assert.equal(walletSettlementVerified(fill, transfers), true);
const sellLogs = [transfer(token, wallet, pool, 100), transfer(quote, pool, wallet, 50, "0x2")];
assert.equal(walletSettlementVerified({ ...fill, side: "sell" }, sellLogs), true);
const precise = "900719925474099312345";
assert.equal(walletSettlementVerified({ ...fill, amount_raw: precise }, [transfer(token, pool, wallet, precise), transfers[1]]), true);
assert.equal(walletSettlementVerified(fill, [...transfers, transfer(token, wallet, other, 1, "0x3")]), false, "pool deltas must not mask wallet fees");
assert.equal(walletSettlementVerified(fill, [transfers[0], transfer(quote, other, pool, 50, "0x2")]), false, "tx sender cannot stand in for actual payer");
assert.equal(walletSettlementVerified(fill, [transfer(token, pool, other, 100), transfers[1]]), false, "tx sender cannot stand in for actual beneficiary");
assert.equal(walletSettlementVerified(fill, [transfers[0], transfers[0], transfers[1]]), true, "duplicate log copies count once");
assert.equal(walletSettlementVerified({ ...fill, amount_raw: "200" }, [transfers[0], transfers[0], transfers[1]]), false, "duplicates cannot fabricate a wallet balance");
assert.equal(walletSettlementVerified(fill, [transfer(token, pool, wallet, 70), transfer(token, pool, wallet, 30, "0x3"), transfers[1]]), true, "actual split receipts can establish exact net settlement");
for (const change of [{ wallet_source: "leg-counterparty" }, { flags: ["NATIVE"] }, { flags: ["NETTED"] }, { amount_raw: null }, { amount_raw: 100 }, { quote_amount_raw: "0" }, { side: "unknown" }]) assert.equal(walletSettlementVerified({ ...fill, ...change }, transfers), false);
assert.equal(walletSettlementVerified(fill, [{ ...transfers[0], blockNumber: "0x65" }, transfers[1]]), false);
assert.equal(walletSettlementVerified(fill, [{ ...transfers[0], removed: true }, transfers[1]]), false);
assert.equal(walletSettlementVerified(fill, [{ ...transfers[0], data: "0x1" }, transfers[1]]), false);
assert.equal(walletSettlementVerified(fill, [{ ...transfers[0], topics: [TRANSFER_TOPIC, `0x1${"0".repeat(63)}`, indexed(wallet)] }, transfers[1]]), false);
console.log("verified-ingestion: snapshot-bound pool admission, metadata completeness and exact wallet settlement passed");
