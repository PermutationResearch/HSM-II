// Reviewed chain-4663 deployment addresses, not symbol or event-signature trust.
// Address source: wock9000/robinhoodpools src/rhpools/lp_chain.py and
// lp_market_protocols.py (comparison checkout 2026-09-07). Uniswap additionally:
// https://github.com/Uniswap/contracts/blob/56928a9/deployments/4663.md
// This authenticates membership in this explicit allowlist; it does not assert
// factory code safety, full-chain discovery, token legitimacy, or LP accounting.
const source = "https://github.com/wock9000/robinhoodpools/blob/1324f8ba7493ea2fe853581b49de46e076264d69/src/rhpools/lp_chain.py";
const deployment = (address, protocol, family) => Object.freeze({ address, protocol, family, source });
export const SUPPORTED_POOL_FACTORIES = Object.freeze({
  4663: Object.freeze([
    deployment("0x8bceaa40b9acdfaedf85adf4ff01f5ad6517937f", "v2", "v2"),
    deployment("0xdaa80fe4ee10de529d98ea4bde15bcaf7f7324b3", "v2", "v2"),
    deployment("0x0d1ebb179cdbca88d74c923c4255cb2b17474afd", "v2", "v2"),
    deployment("0x1f7d7550b1b028f7571e69a784071f0205fd2efa", "v3", "v3"),
    deployment("0x0bfbcf9fa4f9c56b0f40a671ad40e0805a091865", "v3", "pancake"),
    deployment("0xece6ecd61177336ea6fb9b17937ac439d85ee20b", "v3", "extended"),
    deployment("0x1ac9db4a2608ba45d6127b1737949b51bb54b7f3", "v3", "slipstream"),
  ]),
});
const SELECTORS = Object.freeze({ factory: "0xc45a0155", token0: "0x0dfe1681", token1: "0xd21220a7", fee: "0xddca3f43", tickSpacing: "0xd0c93a7c", getPair: "0xe6a43905", getPool: "0x1698ee82", getSlipstreamPool: "0x28af8d0b" });
const ZERO = `0x${"0".repeat(40)}`;
const addressOf = value => typeof value === "string" && /^0x[0-9a-f]{40}$/i.test(value) && value.toLowerCase() !== ZERO ? value.toLowerCase() : null;
const hashOf = value => typeof value === "string" && /^0x[0-9a-f]{64}$/i.test(value) ? value.toLowerCase() : null;
const wordOf = value => typeof value === "string" && /^0x[0-9a-f]{64}$/i.test(value) ? BigInt(value) : null;
const abiAddress = value => typeof value === "string" && /^0x0{24}[0-9a-f]{40}$/i.test(value) ? `0x${value.slice(-40).toLowerCase()}` : null;
const rejected = (reason, retryable = false) => ({ verified: false, retryable, reason });
const snapshotValid = ({ blockNumber, blockHash }) => Number.isSafeInteger(blockNumber) && blockNumber >= 0 && !!hashOf(blockHash);

async function joined(calls) {
  const results = await Promise.allSettled(calls);
  const failure = results.find(result => result.status === "rejected");
  if (failure) throw failure.reason;
  return results.map(result => result.value);
}

/**
 * RPC is injected as async rpc(method, params) -> JSON-RPC result.
 * Caller supplies a confirmed block. Before/after canonical-header checks bind
 * numeric eth_call tags to its hash; the caller still owns finality and reorg
 * rollback. All failures are explicit and transport failures remain retryable.
 */
export async function verifyPoolIdentity(request = {}) { return probeIdentity(request); }

// Only verifyMany can omit individual boundaries: it owns the enclosing real
// chain/header bracket and admits no cached proof before its final check.
async function probeIdentity({ rpc, chainId, address, protocol, blockNumber, blockHash, expectedTokens } = {}, boundary = true) {
  const factories = Number.isSafeInteger(chainId) ? SUPPORTED_POOL_FACTORIES[chainId] : null;
  if (!factories) return rejected("unsupported_chain");
  if (!snapshotValid({ blockNumber, blockHash })) return rejected("invalid_snapshot");
  address = addressOf(address);
  blockHash = hashOf(blockHash);
  if (!address) return rejected("invalid_address");
  if (protocol !== "v2" && protocol !== "v3") return rejected("unsupported_protocol");
  const tag = `0x${blockNumber.toString(16)}`;
  const sameHeader = header => {
    try { return header && BigInt(header.number) === BigInt(blockNumber) && hashOf(header.hash) === blockHash; }
    catch { return false; }
  };
  try {
    if (boundary) {
      const [rpcChain, before] = await joined([rpc("eth_chainId", []), rpc("eth_getBlockByNumber", [tag, false])]);
      if (typeof rpcChain !== "string" || !/^0x[0-9a-f]+$/i.test(rpcChain) || BigInt(rpcChain) !== BigInt(chainId)) return rejected("chain_mismatch");
      if (!sameHeader(before)) return rejected("snapshot_changed", true);
    }
    const call = (to, data) => rpc("eth_call", [{ to, data }, tag]);
    const identity = await joined([call(address, SELECTORS.factory), call(address, SELECTORS.token0), call(address, SELECTORS.token1)]);
    const [factory, token0, token1] = identity.map(abiAddress);
    if (!factory || !token0 || !token1) return rejected("malformed_identity");
    const config = factories.find(entry => entry.address === factory);
    if (!config) return rejected("unsupported_factory");
    if (config.protocol !== protocol) return rejected("protocol_mismatch");
    if (token0 === token1 || token0 === ZERO || token1 === ZERO || token0 > token1) return rejected("invalid_tokens");
    if (expectedTokens && (addressOf(expectedTokens.token0) !== token0 || addressOf(expectedTokens.token1) !== token1)) return rejected("token_mismatch");
    const args = token0.slice(2).padStart(64, "0") + token1.slice(2).padStart(64, "0");
    let feePpm = null;
    let tickSpacing = null;
    let data = SELECTORS.getPair + args;
    if (protocol === "v3") {
      const details = await joined([call(address, SELECTORS.fee), call(address, SELECTORS.tickSpacing)]);
      const [fee, spacing] = details.map(wordOf);
      // Reject negative/noncanonical int24 encodings as well as invalid values.
      if (fee === null || spacing === null || fee > 1_000_000n || spacing <= 0n || spacing > 32767n) return rejected("invalid_parameters");
      feePpm = Number(fee);
      tickSpacing = Number(spacing);
      const slipstream = config.family === "slipstream";
      data = (slipstream ? SELECTORS.getSlipstreamPool : SELECTORS.getPool) + args + (slipstream ? spacing : fee).toString(16).padStart(64, "0");
    }
    const membership = abiAddress(await call(factory, data));
    if (membership !== address) return rejected("membership_mismatch");
    if (boundary && !sameHeader(await rpc("eth_getBlockByNumber", [tag, false]))) return rejected("snapshot_changed", true);
    return {
      verified: true, retryable: false, reason: null,
      pool: { address, protocol, family: config.family, factory, token0, token1, feePpm, tickSpacing,
        proof: { chainId: Number(chainId), blockNumber, blockHash, basis: protocol === "v2" ? "pinned_factory_getPair_membership" : "pinned_factory_getPool_membership" } },
    };
  } catch {
    // Do not surface provider errors: they can contain URLs or credentials.
    return rejected("rpc_unavailable", true);
  }
}

// Coalesce only calls concurrently issued by the identity probes. Bound batch
// size and preserve item failures; a missing/reverted result is never a proof.
function batchTransport(rpc, rpcBatch) {
  if (typeof rpcBatch !== "function") return rpc;
  let queue = [];
  return (method, params) => new Promise((resolve, reject) => {
    queue.push({ method, params, resolve, reject });
    if (queue.length !== 1) return;
    queueMicrotask(async () => {
      const pending = queue;
      queue = [];
      for (let index = 0; index < pending.length; index += 48) {
        const part = pending.slice(index, index + 48);
        try {
          const values = await rpcBatch(part.map(({ method, params }) => ({ method, params })));
          if (!Array.isArray(values) || values.length !== part.length) throw new Error("Incomplete identity batch");
          part.forEach((entry, i) => {
            const value = values[i];
            if (value instanceof Error || value?.error || value === null || value === undefined) entry.reject(new Error("Identity RPC unavailable"));
            else entry.resolve(value);
          });
        } catch (error) { for (const entry of part) entry.reject(error); }
      }
    });
  });
}

const cacheKey = request => JSON.stringify([request.chainId, request.address?.toLowerCase(), request.protocol, request.blockNumber, request.blockHash?.toLowerCase(), request.expectedTokens || null]);

/** Bounded, exact-snapshot cache. Serialized records are metadata hints only. */
export class PoolRegistry {
  constructor({ records = [], maxEntries = 8192 } = {}) {
    this.maxEntries = Number.isSafeInteger(maxEntries) && maxEntries > 0 ? maxEntries : 8192;
    this.cache = new Map();
    this.records = new Map();
    this.pending = new Map();
    this.generation = 0;
    this.counts = { verified: 0, rejected: 0, retryable: 0, cacheHits: 0 };
    for (const record of Array.isArray(records) ? records.slice(-this.maxEntries) : []) {
      if (addressOf(record?.address) && SUPPORTED_POOL_FACTORIES[record?.proof?.chainId]) this.records.set(`${record.proof.chainId}:${record.address.toLowerCase()}`, structuredClone(record));
    }
  }

  async verify(request) {
    const key = cacheKey(request);
    if (this.cache.has(key)) {
      this.counts.cacheHits++;
      return structuredClone(this.cache.get(key));
    }
    if (this.pending.has(key)) return structuredClone(await this.pending.get(key));
    const generation = this.generation;
    const pending = verifyPoolIdentity(request).then(result => generation === this.generation ? result : rejected("snapshot_changed", true));
    this.pending.set(key, pending);
    try {
      const result = await pending;
      if (generation !== this.generation) return rejected("snapshot_changed", true);
      this.counts[result.verified ? "verified" : result.retryable ? "retryable" : "rejected"]++;
      if (result.verified) {
        this.cache.set(key, structuredClone(result));
        this.records.set(`${result.pool.proof.chainId}:${result.pool.address}`, structuredClone(result.pool));
        for (const map of [this.cache, this.records]) while (map.size > this.maxEntries) map.delete(map.keys().next().value);
      }
      return result;
    } finally { if (this.pending.get(key) === pending) this.pending.delete(key); }
  }

  /** Results preserve input pool order. RPC reads remain pinned to this block. */
  async verifyMany({ rpc, rpcBatch = null, chainId, blockNumber, blockHash, pools = [] }) {
    if (!pools.length) return [];
    const allRejected = (reason, retryable = false) => pools.map(() => rejected(reason, retryable));
    if (!Number.isSafeInteger(chainId) || !SUPPORTED_POOL_FACTORIES[chainId]) return allRejected("unsupported_chain");
    if (!snapshotValid({ blockNumber, blockHash })) return allRejected("invalid_snapshot");
    const generation = this.generation;
    const tag = `0x${blockNumber.toString(16)}`;
    const matches = header => {
      try { return BigInt(header?.number) === BigInt(blockNumber) && hashOf(header?.hash) === hashOf(blockHash); }
      catch { return false; }
    };
    try {
      const [actualChain, before] = await joined([rpc("eth_chainId", []), rpc("eth_getBlockByNumber", [tag, false])]);
      if (typeof actualChain !== "string" || !/^0x[0-9a-f]+$/i.test(actualChain) || BigInt(actualChain) !== BigInt(chainId)) return allRejected("chain_mismatch");
      if (!matches(before)) return allRejected("snapshot_changed", true);
      const transport = batchTransport(rpc, rpcBatch);
      const requests = pools.map(pool => ({ ...pool, chainId, blockNumber, blockHash, rpc: transport }));
      const results = [];
      for (let i = 0; i < requests.length; i += 16) {
        results.push(...await joined(requests.slice(i, i + 16).map(request => {
          const cached = this.cache.get(cacheKey(request));
          if (cached) { this.counts.cacheHits++; return Promise.resolve(structuredClone(cached)); }
          return probeIdentity(request, false);
        })));
      }
      if (!matches(await rpc("eth_getBlockByNumber", [tag, false])) || generation !== this.generation) return allRejected("snapshot_changed", true);
      results.forEach((result, index) => {
        this.counts[result.verified ? "verified" : result.retryable ? "retryable" : "rejected"]++;
        if (result.verified) {
          this.cache.set(cacheKey(requests[index]), structuredClone(result));
          this.records.set(`${chainId}:${result.pool.address}`, structuredClone(result.pool));
        }
      });
      for (const map of [this.cache, this.records]) while (map.size > this.maxEntries) map.delete(map.keys().next().value);
      return results;
    } catch { return allRejected("rpc_unavailable", true); }
  }

  snapshot() { return structuredClone([...this.records.values()]); }
  stats() { return { ...this.counts, cachedSnapshots: this.cache.size, metadataRecords: this.records.size, pending: this.pending.size }; }
  clear() { this.generation++; this.cache.clear(); this.records.clear(); this.pending.clear(); }
  // A reorg at `blockNumber` invalidates only proofs pinned at or above it;
  // membership proven at an older, still-canonical block stays valid.
  forgetFrom(blockNumber) {
    this.generation++;
    this.pending.clear();
    for (const [key] of this.cache) {
      let pinned = null;
      try { pinned = JSON.parse(key)[3]; } catch { /* malformed key: drop it */ }
      if (!Number.isSafeInteger(pinned) || pinned >= blockNumber) this.cache.delete(key);
    }
    for (const [key, pool] of this.records) {
      const pinned = pool?.proof?.blockNumber;
      if (!Number.isSafeInteger(pinned) || pinned >= blockNumber) this.records.delete(key);
    }
  }
}
