// Capability-probed finality. Ethereum JSON-RPC defines the safe/finalized
// tags, but an EVM-compatible chain must be tested for them and its semantics
// verified separately. Verified on chain 4663 via the public endpoint: both tags
// are served (~660s and ~1034s behind head). If a provider stops serving them,
// status must downgrade the claim rather than substitute an unlabelled
// heuristic; the research doc's rule is that confirmation depth is a risk
// policy and must be named as such, never called "finalized".

async function blockByTag(rpc, tag) {
  try {
    const block = await rpc("eth_getBlockByNumber", [tag, false]);
    if (!block?.hash || !block?.number) return null;
    return { number: Number.parseInt(block.number, 16), hash: block.hash, parent_hash: block.parentHash ?? null, timestamp: block.timestamp ? Number.parseInt(block.timestamp, 16) : null };
  } catch {
    return null;
  }
}

export async function probeCapabilities(rpc) {
  const latest = await blockByTag(rpc, "latest");
  const safe = await blockByTag(rpc, "safe");
  const finalized = await blockByTag(rpc, "finalized");
  let logsByBlockHash = false;
  if (latest) {
    try {
      const logs = await rpc("eth_getLogs", [{ blockHash: latest.hash }]);
      logsByBlockHash = Array.isArray(logs);
    } catch { logsByBlockHash = false; }
  }
  return {
    safe_tag: Boolean(safe),
    finalized_tag: Boolean(finalized),
    logs_by_block_hash: logsByBlockHash,
    probed_at: Math.floor(Date.now() / 1000),
    evidence: { latest, safe, finalized },
  };
}

export async function readWatermarks(rpc, capabilities = null) {
  const observed = await blockByTag(rpc, "latest");
  const safe = capabilities && !capabilities.safe_tag ? null : await blockByTag(rpc, "safe");
  const finalized = capabilities && !capabilities.finalized_tag ? null : await blockByTag(rpc, "finalized");
  return { observed, safe, finalized, read_at: Math.floor(Date.now() / 1000) };
}

// Canonicality in the research doc's vocabulary. Without a served tag the
// stronger states are simply unreachable -- "unconfirmed" is not a failure.
export function canonicality(blockNumber, watermarks) {
  const n = Number(blockNumber);
  if (!Number.isFinite(n)) return "unconfirmed";
  if (watermarks?.finalized && n <= watermarks.finalized.number) return "finalized";
  if (watermarks?.safe && n <= watermarks.safe.number) return "safe";
  return "unconfirmed";
}

// A confirmation-depth policy, explicitly named as a heuristic for chains or
// providers that do not serve the tags.
export function confirmedByDepth(blockNumber, head, depth) {
  if (!Number.isFinite(Number(head)) || !Number.isInteger(depth) || depth < 0) return null;
  return Number(head) - Number(blockNumber) >= depth ? `confirmed_${depth}` : "unconfirmed";
}
