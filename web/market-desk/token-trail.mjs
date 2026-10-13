// On-demand, bounded view of retained and verified wallet settlements.
// Observed changes are not wallet balances: opening inventory, transfers and
// activity outside this capture are unknown.
const ADDRESS = /^0x[0-9a-f]{40}$/i;
const TX = /^0x[0-9a-f]{64}$/i;
const median = values => {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
};
const observedUnits = rows => {
  if (!rows.every(row => typeof row.amount_text === 'string' && /^\d+(?:\.\d+)?$/.test(row.amount_text))) return null;
  const places = Math.max(...rows.map(row => (row.amount_text.split('.')[1] || '').length));
  if (places > 36) return null;
  const scale = 10n ** BigInt(places);
  const net = rows.reduce((total, row) => {
    const [whole, fraction = ''] = row.amount_text.split('.');
    const units = BigInt(whole) * scale + BigInt((fraction + '0'.repeat(places)).slice(0, places) || '0');
    return total + (row.side === 'buy' ? units : -units);
  }, 0n);
  const sign = net < 0n ? '-' : '+';
  const absolute = net < 0n ? -net : net;
  const decimal = places ? `.${String(absolute % scale).padStart(places, '0').replace(/0+$/, '')}` : '';
  return `${sign}${absolute / scale}${decimal === '.' ? '' : decimal}`;
};
const eligible = (row, canonicalityFor) => row?.origin === 'live-rpc' && row.wallet_source === 'tx-sender'
  && row.wallet_settlement_verified === true && row.pool_verified === true
  && ['safe', 'finalized'].includes(canonicalityFor(row)) && row.canonicality !== 'orphaned' && !row.removed
  && ADDRESS.test(row.wallet) && ADDRESS.test(row.token) && TX.test(row.tx)
  && ['buy', 'sell'].includes(row.side) && Number.isSafeInteger(row.block)
  && Number.isFinite(row.ts) && /^\d{1,78}$/.test(row.amount_raw || '')
  && BigInt(row.amount_raw) > 0n;
const order = (a, b) => a.block - b.block || a.ts - b.ts || String(a.id).localeCompare(String(b.id));

export function buildTokenTrail(fills, token, { maxScan = 50000, maxTokenEvents = 2000, maxWallets = 8, maxEvents = 120, canonicalityFor = row => row.canonicality } = {}) {
  if (!ADDRESS.test(token)) throw new TypeError('invalid token address');
  const address = token.toLowerCase();
  const source = Array.isArray(fills) ? fills : [...fills];
  const scanned = source.slice(-maxScan);
  // Match the accounting projection's transaction/log identity before
  // deciding whether a transaction had more than one distinct swap leg.
  const distinct = new Map();
  for (const row of scanned) {
    const log = row?.log_index ?? row?.logIndex ?? String(row?.id).split(':')[1];
    const key = `${row?.tx}:${Number(log)}`;
    if (!distinct.has(key)) distinct.set(key, row);
  }
  const observations = [...distinct.values()];
  const verified = observations.filter(row => eligible(row, canonicalityFor));
  // A multi-leg routed transaction cannot establish the wallet's individual
  // buy/sell settlement. Exclude every leg, including legs of other tokens.
  const txCounts = new Map();
  for (const row of observations) if (row?.tx && row.canonicality !== 'orphaned' && canonicalityFor(row) !== 'orphaned' && !row.removed) txCounts.set(row.tx, (txCounts.get(row.tx) || 0) + 1);
  const clean = verified.filter(row => txCounts.get(row.tx) === 1);
  const allToken = clean.filter(row => row.token.toLowerCase() === address).sort(order);
  const selected = allToken.slice(-maxTokenEvents);
  const byWallet = new Map();
  for (const row of selected) {
    const wallet = row.wallet.toLowerCase();
    const group = byWallet.get(wallet) || [];
    group.push(row); byWallet.set(wallet, group);
  }
  const ranked = [...byWallet].sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0])).slice(0, maxWallets);
  const shownWallets = new Set(ranked.map(([wallet]) => wallet));
  const visible = selected.filter(row => shownWallets.has(row.wallet.toLowerCase()));
  const profiles = ranked.map(([wallet, rows]) => {
    const lots = [];
    const holds = [];
    let unmatchedSells = 0;
    let change = 0n;
    for (const row of rows) {
      const quantity = BigInt(row.amount_raw);
      if (row.side === 'buy') { lots.push({ quantity, ts: row.ts }); change += quantity; continue; }
      change -= quantity;
      let remaining = quantity;
      for (const lot of lots) {
        if (!remaining) break;
        const matched = remaining < lot.quantity ? remaining : lot.quantity;
        if (matched) holds.push(Math.max(0, row.ts - lot.ts));
        remaining -= matched; lot.quantity -= matched;
      }
      if (remaining) unmatchedSells++;
    }
    return { wallet, events: rows.length, buys: rows.filter(row => row.side === 'buy').length,
      sells: rows.filter(row => row.side === 'sell').length,
      typical_entry_usd: median(rows.filter(row => row.side === 'buy' && Number.isFinite(row.usd) && row.usd >= 0).map(row => row.usd)),
      median_observed_hold_seconds: median(holds), matched_sale_lots: holds.length, unmatched_sells: unmatchedSells,
      observed_change_raw: change.toString(), observed_change_text: observedUnits(rows), symbol: rows.at(-1)?.symbol || null };
  });
  const histories = new Map(ranked.map(([wallet]) => [wallet, new Set([address])]));
  for (const row of clean) {
    const history = histories.get(row.wallet.toLowerCase());
    if (history) history.add(row.token.toLowerCase());
  }
  for (const profile of profiles) {
    profile.repeat_overlap_tokens = [...histories.get(profile.wallet)].filter(value => value !== address
      && [...histories].some(([wallet, tokens]) => wallet !== profile.wallet && tokens.has(value))).length;
  }
  const edges = [];
  for (let i = 0; i < ranked.length; i++) for (let j = i + 1; j < ranked.length; j++) {
    const left = ranked[i][0], right = ranked[j][0];
    const shared = [...histories.get(left)].filter(value => histories.get(right).has(value));
    edges.push({ left, right, shared_tokens: shared.length, other_shared_tokens: shared.filter(value => value !== address).length });
  }
  edges.sort((a, b) => b.other_shared_tokens - a.other_shared_tokens || b.shared_tokens - a.shared_tokens);
  const events = visible.slice(-maxEvents).reverse().map(row => ({
    id: row.id, tx: row.tx.toLowerCase(), block: row.block, token: address, wallet: row.wallet.toLowerCase(),
    ts: row.ts, side: row.side, amount_raw: row.amount_raw, amount_text: row.amount_text || null,
    usd_estimate: Number.isFinite(row.usd) && row.usd >= 0 ? row.usd : null,
    attribution_source: 'tx-sender + verified wallet settlement', canonicality: canonicalityFor(row),
  }));
  const first = selected[0], last = selected.at(-1);
  const buys = selected.filter(row => row.side === 'buy').length;
  const sells = selected.length - buys;
  const latest = selected.at(-1);
  const repeated = profiles.filter(row => row.buys && row.sells).length;
  const extraOverlap = edges.filter(edge => edge.other_shared_tokens > 0).length;
  return {
    schema: 'token-trail/v1', token: address, symbol: last?.symbol || null,
    coverage: { scope: 'retained verified settlements', complete: false, scanned: scanned.length,
      scan_capped: source.length > scanned.length, token_events: allToken.length,
      token_capped: allToken.length > selected.length, wallet_count: byWallet.size,
      wallet_capped: byWallet.size > ranked.length, ledger_capped: visible.length > events.length,
      from_ts: first?.ts ?? null, to_ts: last?.ts ?? null,
      note: 'Sampled or incomplete chain history. Opening inventory, transfers, other venues and gas are unknown.' },
    summary: { buys, sells, wallets: byWallet.size,
      text: selected.length ? `${buys} observed ${buys === 1 ? 'buy' : 'buys'} and ${sells} observed ${sells === 1 ? 'sell' : 'sells'} across ${byWallet.size} ${byWallet.size === 1 ? 'wallet' : 'wallets'} in the retained span. Latest: ${latest.side} by ${latest.wallet.slice(0, 8)}…${latest.wallet.slice(-4)} at block ${latest.block}. ${repeated} displayed wallets both bought and sold; ${extraOverlap} wallet pairs also share another observed token.` : 'No verified direct wallet settlements for this token in the retained span.' },
    profiles, edges: edges.slice(0, 12), events,
  };
}
