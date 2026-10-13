// Exact-blockHash log retrieval (EIP-234). A height/range query can race a
// reorg and return logs from whichever block the node holds at that height; a
// hash query pins the exact block. This module also makes "provider testimony"
// concrete: every returned log must carry the requested blockHash, and an
// unknown hash is a distinct outcome, not an empty block.
//
// Verified on the public endpoint: an unknown blockHash returns JSON-RPC error
// -32000 "unknown block" (not []), so the two cases are separable. Requires a
// THROWING rpc(method, params); a batch helper that maps errors to null cannot
// distinguish them.

export const TRUST_TIERS = Object.freeze({
  testimony: "provider-testimony",   // any JSON from one hosted RPC, by number
  pinned: "hash-pinned",             // fetched by exact blockHash and every log's blockHash matched
  verified: "header-verified",       // reserved: receipts proven against a canonical receiptsRoot (not implemented)
});

function isUnknownBlock(error) {
  const message = String(error?.message || error || "");
  return error?.code === -32000 || /unknown block|block not found|header not found/i.test(message);
}

export async function fetchLogsByBlockHash(rpc, blockHash, topics = null) {
  const hash = String(blockHash || "").toLowerCase();
  if (!/^0x[0-9a-f]{64}$/.test(hash)) throw new TypeError("blockHash must be a 32-byte hex string");
  const filter = topics ? { blockHash: hash, topics } : { blockHash: hash };
  let logs;
  try {
    logs = await rpc("eth_getLogs", [filter]);
  } catch (error) {
    if (isUnknownBlock(error)) return { status: "unknown-block", blockHash: hash, logs: [], trust: TRUST_TIERS.testimony, error: String(error.message || error) };
    throw error;
  }
  if (!Array.isArray(logs)) return { status: "malformed", blockHash: hash, logs: [], trust: TRUST_TIERS.testimony };
  const mismatched = logs.filter((log) => String(log.blockHash || "").toLowerCase() !== hash).length;
  if (mismatched > 0) {
    // The provider answered a question we did not ask. Keep nothing from it.
    return { status: "provider-mismatch", blockHash: hash, logs: [], mismatched, trust: TRUST_TIERS.testimony };
  }
  return { status: "ok", blockHash: hash, logs, trust: TRUST_TIERS.pinned };
}

export function trustTier({ fetchedByHash = false, allHashesMatch = false, headerVerified = false } = {}) {
  if (headerVerified) return TRUST_TIERS.verified;
  if (fetchedByHash && allHashesMatch) return TRUST_TIERS.pinned;
  return TRUST_TIERS.testimony;
}
