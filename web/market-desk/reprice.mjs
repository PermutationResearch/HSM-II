// Rebuilds the fill projection of a capture database from its raw events.
//
// Fills are inferred rows (leg pairing + pricing) over stored Transfer and Swap
// logs. When that inference changes, rows written by the previous decoder are
// wrong in ways the reader cannot see, so the projection is rebuilt: every
// canonical block's events are replayed through the same `tradesFromLogs` the
// live path uses, and the block's fills are replaced in one transaction. The
// decoder version is recorded in the database's metadata so the rebuild runs
// once per upgrade: at boot (server.mjs) or on demand (reprice-cli.mjs, which
// lives apart from this module because it imports server.mjs and server.mjs
// imports this). Raw events and blocks are never rewritten.
//
// Captured token metadata and sender evidence are independent of projections.
// Legacy databases may still infer decimals from prior fills; raw logs without
// either source of decimals remain unscaled unless prepareBlock resolves them.
import { TRANSFER_TOPIC } from "./swap-legs.mjs";

export function decimalsFromFill(raw, amount) {
  if (typeof raw !== "string" || !/^\d+$/.test(raw)) return null;
  const scaled = Number(amount);
  if (!Number.isFinite(scaled) || scaled <= 0) return null;
  const ratio = Number(BigInt(raw)) / scaled;
  if (!Number.isFinite(ratio) || ratio <= 0) return null;
  const decimals = Math.round(Math.log10(ratio));
  if (decimals < 0 || decimals > 77) return null;
  // The scaled amount is truncated to eight fraction digits, so the ratio is
  // only approximately a power of ten; reject anything not close to one.
  return Math.abs(Math.log10(ratio) - decimals) < 0.05 ? decimals : null;
}

// token -> { symbol, name, decimals, resolved } learned from existing rows.
export function metadataFromFills(fills) {
  const learned = new Map();
  const learn = (token, candidate) => {
    if (!token) return;
    const current = learned.get(token) ?? { symbol: null, name: null, decimals: null, resolved: false };
    learned.set(token, {
      symbol: current.symbol ?? candidate.symbol ?? null,
      name: current.name ?? candidate.name ?? null,
      decimals: Number.isInteger(current.decimals) ? current.decimals : candidate.decimals,
      resolved: current.resolved || Boolean(candidate.resolved),
    });
  };
  for (const fill of fills || []) {
    learn(fill.token, {
      symbol: fill.symbol_resolved ? fill.symbol : null,
      name: fill.symbol_resolved ? fill.name : null,
      decimals: decimalsFromFill(fill.amount_raw, fill.amount),
      resolved: Boolean(fill.symbol_resolved),
    });
    learn(fill.quote_token, {
      symbol: fill.quote_symbol ?? null,
      name: null,
      decimals: decimalsFromFill(fill.quote_amount_raw, fill.quote_amount),
      // A quote that priced the row as an anchor was a resolved, matching contract.
      resolved: fill.priced === "anchor",
    });
  }
  return learned;
}

// Async so a caller can yield between batches (`yieldBetweenBatches`): at boot
// the HTTP server keeps answering from the database while the replay runs.
export async function repriceCapture({
  store, decoderVersion, tradesFromLogs, rememberMetadata, tokenMetadata, priceBook, swapTopics,
  sampler = null, force = false, dryRun = false, batchBlocks = 200, yieldBetweenBatches = null, prepareBlock = null, log = () => {},
}) {
  if (!store || !decoderVersion || typeof tradesFromLogs !== "function") throw new TypeError("store, decoderVersion and tradesFromLogs are required");
  const stored = store.getMetadata("decoder_version");
  if (stored === decoderVersion && !force) return { skipped: true, decoder_version: stored };

  const before = store.canonicalFills();
  const priorByIdentity = new Map(before.map(fill => [`${fill.block_hash}:${fill.id}`, fill]));
  const senderByTx = new Map();
  const stampByBlock = new Map();
  for (const fill of before) {
    if (fill.wallet_source === "tx-sender" && fill.tx && fill.wallet) senderByTx.set(fill.tx, fill.wallet);
    if (fill.block_hash && !stampByBlock.has(fill.block_hash) && Number.isFinite(Number(fill.ts))) {
      stampByBlock.set(fill.block_hash, { ts: Number(fill.ts), estimated: Boolean(fill.ts_estimated) });
    }
  }
  let learnedTokens = 0;
  for (const [token, learned] of metadataFromFills(before)) {
    const current = tokenMetadata.get(token);
    if (current?.resolved && Number.isInteger(current.decimals)) continue;
    if (!Number.isInteger(learned.decimals)) continue;
    rememberMetadata(token, {
      ...(current ?? {}),
      symbol: current?.symbol ?? learned.symbol,
      name: current?.name ?? learned.name,
      decimals: learned.decimals,
      resolved: Boolean(current?.resolved) || learned.resolved,
      retryAfterBlock: current?.retryAfterBlock ?? 0,
    });
    learnedTokens += 1;
  }

  // The replay is deterministic from raw data: no price carried over from the
  // projection being rebuilt, and ingest counters are not the replay's to bump.
  priceBook.clear();
  const counters = sampler ? { tradesSeen: sampler.tradesSeen, truncatedBlocks: sampler.truncatedBlocks } : null;

  const blocks = store.canonicalBlocks();
  const isSwap = (topic) => (swapTopics ? Boolean(swapTopics[topic]) : topic !== TRANSFER_TOPIC);
  let fillsAfter = 0, pricedAfter = 0, blocksWithFills = 0;
  for (let offset = 0; offset < blocks.length; offset += batchBlocks) {
    const entries = [];
    for (const block of blocks.slice(offset, offset + batchBlocks)) {
      // The live path sees a block's logs in log-index order; keep that order
      // so pairing is replayed exactly, not in the store's text order.
      const events = store.canonicalEvents(block.hash).sort((a, b) => Number(a.logIndex) - Number(b.logIndex));
      const evidence = store.blockEvidence?.(block.hash) ?? { tokenMetadata: [], poolProofs: [], senderByTx: [] };
      const restoreMetadata = (values) => {
        const entries = values instanceof Map ? values : Array.isArray(values) ? values : Object.entries(values ?? {});
        for (const [token, metadata] of entries) {
          if (!Number.isInteger(metadata?.decimals)) continue;
          rememberMetadata(token, { ...metadata });
        }
      };
      restoreMetadata(evidence.tokenMetadata);
      const prepared = await prepareBlock?.({ block, events, evidence });
      if (prepared?.tokenMetadata) restoreMetadata(prepared.tokenMetadata);
      const blockSenders = new Map(senderByTx);
      // Only persisted original transaction proof can acquire tx-sender provenance.
      for (const [tx, sender] of evidence.senderByTx ?? []) blockSenders.set(tx, sender);
      const transfers = events.filter((event) => event.topics?.[0] === TRANSFER_TOPIC);
      const swaps = events.filter((event) => isSwap(event.topics?.[0]));
      const stamp = block.timestamp !== null
        ? { ts: block.timestamp, estimated: false }
        : stampByBlock.get(block.hash) ?? { ts: null, estimated: true };
      const fills = swaps.length ? tradesFromLogs(block.number, stamp, transfers, swaps, blockSenders) : [];
      for (const fill of fills) {
        fill.block_hash = block.hash;
        const prior = priorByIdentity.get(`${block.hash}:${fill.id}`);
        for (const field of ["trust", "block_hash_verified", "canonicality"]) {
          if (fill[field] === undefined && prior?.[field] !== undefined) fill[field] = prior[field];
        }
        if (fill.priced) pricedAfter += 1;
      }
      fillsAfter += fills.length;
      if (fills.length) blocksWithFills += 1;
      entries.push({ hash: block.hash, number: block.number, fills, ...(prepared?.projectionComplete === false ? { projectionComplete: false } : {}) });
    }
    if (!dryRun) store.replaceFills(entries);
    log(`repriced ${Math.min(offset + batchBlocks, blocks.length)}/${blocks.length} blocks`);
    if (yieldBetweenBatches) await yieldBetweenBatches();
  }
  const dangling = store.danglingFills({ remove: !dryRun });
  if (!dryRun) store.setMetadata("decoder_version", decoderVersion);
  if (counters) { sampler.tradesSeen = counters.tradesSeen; sampler.truncatedBlocks = counters.truncatedBlocks; }

  return {
    skipped: false,
    dry_run: dryRun,
    decoder_version: decoderVersion,
    previous_version: stored,
    blocks: blocks.length,
    blocks_with_fills: blocksWithFills,
    fills_before: before.length,
    priced_before: before.filter((fill) => fill.priced).length,
    fills_after: fillsAfter,
    priced_after: pricedAfter,
    dangling_removed: dryRun ? 0 : dangling,
    dangling_found: dangling,
    tokens_learned: learnedTokens,
  };
}
