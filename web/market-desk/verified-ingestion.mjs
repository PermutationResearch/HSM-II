import { TRANSFER_TOPIC, V2_SWAP_TOPIC, V3_SWAP_TOPIC, CL_SWAP_EXTENDED_TOPIC, V4_SWAP_TOPIC, V4_POOL_MANAGER } from "./swap-legs.mjs";
import { verifyPoolIdentity } from "./pool-registry.mjs";

const ADDRESS = /^0x[0-9a-f]{40}$/i;
const HASH = /^0x[0-9a-f]{64}$/i;
const WORD = /^0x[0-9a-f]{64}$/i;
const addressOf = value => typeof value === "string" && ADDRESS.test(value) ? value.toLowerCase() : null;
const hashOf = value => typeof value === "string" && HASH.test(value) ? value.toLowerCase() : null;
const quantity = value => {
  if (typeof value !== "number" && !(typeof value === "string" && /^(?:0x[0-9a-f]+|[0-9]+)$/i.test(value))) return null;
  const parsed = Number(value);
  return Number.isSafeInteger(parsed) && parsed >= 0 ? parsed : null;
};
const fail = message => { const error = new Error(message); error.retryable = true; throw error; };
const protocolOf = log => ({ [V2_SWAP_TOPIC]: "v2", [V3_SWAP_TOPIC]: "v3", [CL_SWAP_EXTENDED_TOPIC]: "v3", [V4_SWAP_TOPIC]: "v4" })[log.topics?.[0]?.toLowerCase()] || null;

/** Prepare one confirmed block; no shared metadata or projections mutate here. */
export async function prepareVerifiedBlock({ rpc, rpcBatch = null, chainId, header, transferLogs = [], swapLogs = [], registry, resolveMetadata }) {
  const blockNumber = quantity(header?.number);
  const blockHash = hashOf(header?.hash);
  if (blockNumber === null || !blockHash) fail("Invalid block snapshot");
  for (const log of [...transferLogs, ...swapLogs]) {
    if (log.removed || quantity(log.blockNumber) !== blockNumber || hashOf(log.blockHash) !== blockHash || !hashOf(log.transactionHash)) fail("Log does not belong to the canonical block snapshot");
  }
  const snapshotRpc = async (method, params) => {
    try { return await rpc(method, params); }
    catch { fail("RPC unavailable while verifying block snapshot"); }
  };
  const actualChain = quantity(await snapshotRpc("eth_chainId", []));
  if (actualChain !== chainId) fail("RPC chain does not match the ingestion chain");
  const accepted = [], excludedPools = [], unresolvedPools = [];
  const poolProofs = new Map(), groups = new Map();
  for (const log of swapLogs) {
    const address = addressOf(log.address), protocol = protocolOf(log);
    const poolId = protocol === "v4" ? hashOf(log.topics?.[1]) : null;
    const key = protocol === "v4" ? `${address}:${poolId}` : `${address}:${protocol}`;
    if (!groups.has(key)) groups.set(key, { address, protocol, poolId, logs: [] });
    groups.get(key).logs.push(log);
  }
  const groupedLegacy = [...groups.values()].filter(group => group.address && ["v2", "v3"].includes(group.protocol));
  const bulkResults = new Map();
  if (typeof registry?.verifyMany === "function" && groupedLegacy.length) {
    let results;
    try {
      results = await registry.verifyMany({ rpc, rpcBatch, chainId, blockNumber, blockHash, pools: groupedLegacy.map(({ address, protocol }) => ({ address, protocol })) });
    } catch { results = []; }
    groupedLegacy.forEach((group, index) => bulkResults.set(group, results[index] ?? { verified: false, retryable: true, reason: "rpc_unavailable" }));
  }
  // Bulk verification shares one canonical boundary for all legacy pools;
  // simple injected registries retain the single-pool compatibility path.
  for (const group of groups.values()) {
    const { address, protocol, poolId, logs } = group;
    let result;
    if (!address || !protocol) result = { verified: false, reason: "unsupported_event" };
    else if (protocol === "v4") {
      result = chainId === 4663 && address === V4_POOL_MANAGER && poolId
        ? { verified: true, pool: { address, protocol, poolId, proof: { chainId, blockNumber, blockHash, basis: "canonical_v4_manager" } } }
        : { verified: false, reason: "unsupported_v4_identity" };
    } else if (bulkResults.has(group)) result = bulkResults.get(group);
    else {
      try {
        const request = { rpc, chainId, address, protocol, blockNumber, blockHash };
        result = registry ? await registry.verify(request) : await verifyPoolIdentity(request);
      } catch { result = { verified: false, retryable: true, reason: "rpc_unavailable" }; }
    }
    if (result.verified) {
      accepted.push(...logs);
      poolProofs.set(protocol === "v4" ? `${address}:${poolId}` : address, result.pool);
    } else {
      (result.retryable ? unresolvedPools : excludedPools).push({ address, protocol, poolId, reason: result.reason, swapCount: logs.length });
    }
  }
  // V2/V3 proof currencies identify every asset needed to decode their legs.
  // V4 events do not name currencies: retain its full transaction settlement
  // graph, including wrapping and routes, until pool-key evidence is available.
  const v4Txs = new Set(accepted.filter(log => protocolOf(log) === "v4").map(log => log.transactionHash.toLowerCase()));
  const addresses = new Set();
  for (const log of transferLogs) {
    if (v4Txs.has(log.transactionHash.toLowerCase()) && log.topics?.[0]?.toLowerCase() === TRANSFER_TOPIC && addressOf(log.address)) addresses.add(log.address.toLowerCase());
  }
  for (const pool of poolProofs.values()) for (const token of [pool.token0, pool.token1]) if (addressOf(token)) addresses.add(token.toLowerCase());
  let resolved = new Map();
  if (addresses.size) {
    try { resolved = await resolveMetadata([...addresses], header); }
    catch { /* Leave metadata pending; the parent retries this block. */ }
  }
  const tokenMetadata = new Map(), unresolvedTokens = [];
  for (const address of addresses) {
    const metadata = resolved instanceof Map ? resolved.get(address) : null;
    if (metadata?.resolved === true && Number.isInteger(metadata.decimals) && metadata.decimals >= 0 && metadata.decimals <= 36) tokenMetadata.set(address, structuredClone(metadata));
    else unresolvedTokens.push(address);
  }
  // Metadata calls are part of this snapshot too. Do not commit any returned
  // proof or decimals until the original height still has its original hash.
  const after = await snapshotRpc("eth_getBlockByNumber", [`0x${blockNumber.toString(16)}`, false]);
  if (quantity(after?.number) !== blockNumber || hashOf(after?.hash) !== blockHash) fail("Block snapshot changed during pool or metadata verification");
  const admitted = new Set(accepted);
  return { swapLogs: swapLogs.filter(log => admitted.has(log)), tokenMetadata, poolProofs, projectionComplete: unresolvedPools.length === 0 && unresolvedTokens.length === 0, excludedPools, unresolvedPools, unresolvedTokens };
}

const exactUnits = value => typeof value === "string" && /^[0-9]+$/.test(value) && BigInt(value) > 0n ? BigInt(value) : null;
const topicAddress = value => typeof value === "string" && /^0x0{24}[0-9a-f]{40}$/i.test(value) ? `0x${value.slice(-40).toLowerCase()}` : null;

/**
 * A transaction sender is not necessarily the payer or beneficiary. Certify
 * only when that wallet's actual ERC-20 net transfers explain BOTH exact legs.
 * This intentionally excludes native/netted reconstruction and ambiguous routes.
 */
export function walletSettlementVerified(fill, transferLogs) {
  const wallet = addressOf(fill?.wallet), token = addressOf(fill?.token), quote = addressOf(fill?.quote_token), tx = hashOf(fill?.tx);
  const amount = exactUnits(fill?.amount_raw), quoteAmount = exactUnits(fill?.quote_amount_raw);
  const block = quantity(fill?.block);
  if (!wallet || !token || !quote || token === quote || !tx || block === null || !amount || !quoteAmount || fill.wallet_source !== "tx-sender" || !["buy", "sell"].includes(fill.side) || fill.flags?.some(flag => ["NATIVE", "NETTED"].includes(flag))) return false;
  const totals = new Map([[token, 0n], [quote, 0n]]), seen = new Map();
  let blockHash = hashOf(fill.block_hash);
  for (const log of transferLogs || []) {
    if (hashOf(log.transactionHash) !== tx || !totals.has(addressOf(log.address))) continue;
    if (log.topics?.[0]?.toLowerCase() !== TRANSFER_TOPIC) continue;
    const from = topicAddress(log.topics[1]), to = topicAddress(log.topics[2]);
    const logHash = hashOf(log.blockHash), index = quantity(log.logIndex);
    if (log.removed || quantity(log.blockNumber) !== block || !logHash || (blockHash && blockHash !== logHash) || index === null || log.topics.length !== 3 || !from || !to || !WORD.test(log.data)) return false;
    blockHash ||= logHash;
    const address = addressOf(log.address), raw = BigInt(log.data);
    const signature = `${address}:${from}:${to}:${raw}`;
    if (seen.has(index)) {
      if (seen.get(index) !== signature) return false;
      continue;
    }
    seen.set(index, signature);
    totals.set(address, totals.get(address) + (to === wallet ? raw : 0n) - (from === wallet ? raw : 0n));
  }
  const sign = fill.side === "buy" ? 1n : -1n;
  return totals.get(token) === sign * amount && totals.get(quote) === -sign * quoteAmount;
}
