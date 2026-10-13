// Independent dimensions: a live chain head does not establish any of these.
export function coverageDimensions({ capture, history, registry, prices = [], head = null, ttl = 600, now = Math.floor(Date.now()/1000), snapshot = null, accounting = null, demo = false }) {
  const fresh = prices.filter(price => Number.isFinite(head) && price.block <= head && head - price.block <= ttl && Number.isFinite(price.timestamp) && now >= price.timestamp && now - price.timestamp <= 90).length;
  const writer = capture?.writer;
  const durable = capture?.backend === 'sqlite-wal';
  const pending = (writer?.queued || 0) + (writer?.in_flight || 0);
  const historyComplete = durable && !capture?.storage?.paused && !history?.reorg_pending && history?.next_missing === null && Number.isSafeInteger(history?.from) && Number.isSafeInteger(history?.to) && history.to >= history.from && !pending && !writer?.errors && !writer?.dropped_blocks;
  return {
    prices: { state: demo ? 'demo' : !prices.length ? 'unavailable' : fresh === prices.length ? 'fresh' : fresh ? 'partial' : 'stale', fresh_tokens: fresh, held_tokens: prices.length, note: 'Trade-derived marks expire independently; stablecoin anchors assume $1. Each trade retains its event-time valuation.' },
    history: { state: demo ? 'demo' : !durable ? 'not-persistent' : capture?.storage?.paused ? 'capture-paused' : historyComplete ? 'complete-in-range' : 'incomplete', complete: historyComplete, storage: capture?.storage ?? null, from_block: history?.from ?? null, to_block: history?.to ?? null, next_missing: history?.next_missing ?? null, pending_writes: pending, retention_blocks: capture?.retention_blocks ?? null, note: 'Completeness covers fetched logs in the stated block range only; it excludes earlier history, unsupported pools and full wallet economics.' },
    catalog: { state: 'limited', verified_pools: registry?.metadataRecords ?? 0, note: 'Seven reviewed V2/V3 factories and the chain-4663 V4 manager. Event signatures alone never authenticate a V2/V3 pool; discovery is limited to observed candidates.' },
    snapshot: { state: !snapshot ? 'unavailable' : now - snapshot.read_at > 90 ? 'stale' : 'consistent', ...snapshot, note: 'Related contract reads share the stated block and pass a before/after hash check. Confirmation depth is a policy, not finality.' },
    accounting: { state: demo ? 'demo' : accounting?.accepted_fills ? 'partial' : 'unavailable', ...accounting, note: 'FIFO matches observed, confirmed sender settlements only. Missing opening inventory, prices, gas and external transfers prevent a complete wallet P/L claim.' },
  };
}
