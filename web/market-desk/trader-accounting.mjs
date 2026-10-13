// Rebuildable FIFO accounting over observed, confirmed wallet settlements.
// This is matched observed cost, NOT a wallet balance/tax/economic ledger:
// transfers, pre-observation inventory, gas and unobserved venues are absent.
const ADDRESS = /^0x[0-9a-f]{40}$/i;
const finite = (value) => typeof value === 'number' && Number.isFinite(value);
const priced = (value) => finite(value) && value >= 0 ? value : null;
const sumKnown = (values) => {
  if (!values.length || !values.every(finite)) return null;
  const total = values.reduce((sum, value) => sum + value, 0);
  return finite(total) ? total : null;
};
const units = (value) => typeof value === 'string' && /^\d{1,78}$/.test(value) && BigInt(value) > 0n ? BigInt(value) : null;
// Quantities remain BigInts; only the bounded [0,1] fraction enters USD math.
const fraction = (part, whole) => Number(part) / Number(whole);
const orderIndex = (value) => typeof value === 'string' && /^0x[0-9a-f]+$/i.test(value) ? Number.parseInt(value, 16) : Number(value);
const logIndex = (fill) => orderIndex(fill.log_index ?? fill.logIndex ?? String(fill.id).split(':')[1]);
const eventKey = (fill) => `${fill.tx}:${logIndex(fill)}`;
const positionKey = (fill) => `${String(fill.wallet ?? '').toLowerCase()}:${String(fill.token ?? '').toLowerCase()}`;
const chronology = (a, b) => a.block - b.block || logIndex(a) - logIndex(b) || String(a.tx).localeCompare(String(b.tx));

function exclusion(fill, routed) {
  if (fill.canonicality === 'orphaned' || fill.removed === true) return 'orphaned';
  if (fill.origin !== 'live-rpc') return 'legacy_or_fixture';
  if (fill.pool_verified !== true) return 'unverified_pool';
  if (fill.wallet_source !== 'tx-sender') return 'derived_actor';
  if (fill.wallet_settlement_verified !== true) return 'unverified_wallet_settlement';
  if (!['safe', 'finalized'].includes(fill.canonicality)) return 'unconfirmed';
  if (!ADDRESS.test(fill.wallet) || !ADDRESS.test(fill.token) || !['buy', 'sell'].includes(fill.side)
      || !Number.isSafeInteger(fill.block) || fill.block < 0 || !Number.isSafeInteger(logIndex(fill))
      || !fill.tx || !finite(fill.ts)) return 'invalid_evidence';
  if (!units(fill.amount_raw)) return 'missing_exact_quantity';
  if (routed.has(fill.tx)) return 'routed_transaction';
  return null;
}

function traderFor(fill) {
  return {
    address: fill.wallet.toLowerCase(), handle: fill.handle || fill.wallet,
    display_name: fill.display_name || fill.wallet, followers: fill.followers ?? null,
    profile_url: null, fills: 0, buys: 0, sells: 0, volume: 0, unpriced_fills: 0,
    last_ts: fill.ts, realized_pnl: null, matched_pnl_usd: null,
    closed_trades: 0, wins: 0, best_trade: null, worst_trade: null,
    open_bags: 0, open_cost: null, open_value: null, unrealized_pnl: null,
    net_pnl: null, win_rate: null, state: 'observed', active: true,
    accounting_basis: 'observed_fifo_matches', economics_complete: false,
  };
}

/**
 * Call with the canonical retained fill set after replay or rollback. No hidden
 * mutable ledger survives between calls. The newest maxFills distinct events
 * are used; truncation explicitly downgrades coverage. USD values are estimates
 * from each fill, while matching and residual quantities use exact base units.
 */
export function buildTraderAccounting(fills, { maxFills = 100000, historyComplete = false } = {}) {
  if (!Array.isArray(fills)) throw new TypeError('fills must be an array');
  if (!Number.isSafeInteger(maxFills) || maxFills < 1 || maxFills > 1000000) throw new RangeError('maxFills must be between 1 and 1000000');
  const unique = new Map();
  let duplicateFills = 0;
  for (const fill of fills) {
    if (!fill || typeof fill !== 'object') continue;
    const key = eventKey(fill);
    if (unique.has(key)) { duplicateFills += 1; continue; }
    unique.set(key, fill);
  }
  const sorted = [...unique.values()].sort(chronology);
  const truncated = sorted.length > maxFills;
  const observations = sorted.slice(-maxFills);
  const txCounts = new Map();
  for (const fill of sorted) {
    if (fill.canonicality === 'orphaned' || fill.removed === true) continue;
    txCounts.set(fill.tx, (txCounts.get(fill.tx) || 0) + 1);
  }
  const routed = new Set([...txCounts].filter(([, count]) => count > 1).map(([tx]) => tx));
  const inventory = new Map();
  const traders = new Map();
  const closed = [];
  const accepted = [];
  const exclusions = {};
  for (const fill of observations) {
    const key = positionKey(fill);
    const reason = exclusion(fill, routed);
    if (reason) {
      exclusions[reason] = (exclusions[reason] || 0) + 1;
      // An unknown intervening canonical event may have spent these lots. It
      // cannot leave apparently trustworthy inventory for a later sale.
      if (reason !== 'orphaned') inventory.delete(key);
      continue;
    }
    accepted.push(fill);
    const traderKey = fill.wallet.toLowerCase();
    if (!traders.has(traderKey)) traders.set(traderKey, traderFor(fill));
    const trader = traders.get(traderKey);
    trader.fills += 1;
    trader[fill.side === 'buy' ? 'buys' : 'sells'] += 1;
    trader.last_ts = Math.max(trader.last_ts, fill.ts);
    if (priced(fill.usd) === null) trader.unpriced_fills += 1;
    else trader.volume += fill.usd;
    if (!inventory.has(key)) inventory.set(key, { wallet: traderKey, token: fill.token.toLowerCase(), symbol: fill.symbol, lots: [], head: 0 });
    const position = inventory.get(key);
    const amount = units(fill.amount_raw);
    if (fill.side === 'buy') {
      position.lots.push({ amount, cost: priced(fill.usd), ts: fill.ts, id: fill.id, estimated: fill.priced === 'derived' || fill.price_kind === 'trade_spot_derived' });
      continue;
    }
    let remaining = amount;
    let cost = 0;
    let costKnown = true;
    let opened = null;
    let estimated = fill.priced === 'derived' || fill.price_kind === 'trade_spot_derived';
    let matchedLots = 0;
    while (remaining > 0n && position.head < position.lots.length) {
      const lot = position.lots[position.head];
      const take = remaining < lot.amount ? remaining : lot.amount;
      const share = take === lot.amount ? 1 : fraction(take, lot.amount);
      const lotCost = lot.cost === null ? null : lot.cost * share;
      if (lotCost === null) costKnown = false;
      else { cost += lotCost; lot.cost -= lotCost; }
      opened = opened === null ? lot.ts : Math.min(opened, lot.ts);
      estimated ||= lot.estimated;
      matchedLots += 1;
      lot.amount -= take;
      remaining -= take;
      if (lot.amount === 0n) position.head += 1;
    }
    const proceeds = priced(fill.usd);
    const matched = amount - remaining;
    const matchedProceeds = proceeds === null || matched === 0n ? null : proceeds * fraction(matched, amount);
    const matchedPnl = costKnown && matchedProceeds !== null ? matchedProceeds - cost : null;
    costKnown &&= finite(cost);
    const complete = remaining === 0n && costKnown && proceeds !== null && finite(proceeds - cost);
    closed.push({
      id: fill.id, wallet: traderKey, token: fill.token.toLowerCase(), symbol: fill.symbol,
      handle: trader.handle, followers: trader.followers, profile_url: null, is_stock: fill.is_stock ?? 0,
      tx: fill.tx, block: fill.block, canonicality: fill.canonicality,
      opened_ts: opened, closed_ts: fill.ts, hold_seconds: opened === null ? null : Math.max(0, fill.ts - opened),
      amount_raw: amount.toString(), matched_amount_raw: matched.toString(), unmatched_amount_raw: remaining.toString(),
      cost_sold: remaining === 0n && costKnown ? cost : null, proceeds_usd: proceeds,
      matched_cost_usd: costKnown && matched > 0n ? cost : null, matched_proceeds_usd: matchedProceeds,
      matched_pnl_usd: matchedPnl, pnl_usd: complete ? proceeds - cost : null,
      pnl_pct: complete && cost > 0 ? (proceeds - cost) / cost * 100 : null,
      buys: matchedLots, sells: 1, position_fully_closed: remaining === 0n && position.head === position.lots.length,
      accounting_basis: 'observed_fifo_matches', economics_complete: false,
      coverage: { cost: remaining > 0n ? 'unknown_opening_inventory' : costKnown ? 'observed' : 'unpriced_purchase',
        proceeds: proceeds === null ? 'unpriced_sale' : 'observed', estimated_prices: estimated,
        qualifiers: ['observed_inventory_only', 'transfers_excluded', 'gas_excluded', 'unobserved_venues_excluded'] },
    });
  }
  const positions = [...inventory.values()].filter((entry) => entry.head < entry.lots.length).map((entry) => ({
    wallet: entry.wallet, token: entry.token, symbol: entry.symbol,
    amount_raw: entry.lots.slice(entry.head).reduce((sum, lot) => sum + lot.amount, 0n).toString(),
    cost_usd: sumKnown(entry.lots.slice(entry.head).map((lot) => lot.cost)), value_usd: null, unrealized_pnl: null,
    accounting_basis: 'observed_remaining_lots',
  }));
  const salesByWallet = Map.groupBy(closed, (row) => row.wallet);
  const positionsByWallet = Map.groupBy(positions, (row) => row.wallet);
  for (const trader of traders.values()) {
    const sales = salesByWallet.get(trader.address) || [];
    const pricedSales = sales.filter((row) => row.pnl_usd !== null);
    const held = positionsByWallet.get(trader.address) || [];
    trader.known_volume = finite(trader.volume) ? trader.volume : null;
    if (trader.unpriced_fills || !finite(trader.volume)) trader.volume = null;
    trader.realized_pnl = sumKnown(sales.map((row) => row.pnl_usd));
    trader.matched_pnl_usd = sumKnown(sales.map((row) => row.matched_pnl_usd).filter(finite));
    trader.closed_trades = sales.length;
    trader.priced_sales = pricedSales.length;
    trader.wins = pricedSales.filter((row) => row.pnl_usd > 0).length;
    trader.win_rate = sales.length && pricedSales.length === sales.length ? trader.wins / sales.length : null;
    trader.best_trade = pricedSales.length ? pricedSales.reduce((best, row) => Math.max(best, row.pnl_usd), -Infinity) : null;
    trader.worst_trade = pricedSales.length ? pricedSales.reduce((worst, row) => Math.min(worst, row.pnl_usd), Infinity) : null;
    trader.open_bags = held.length;
    trader.open_cost = sumKnown(held.map((row) => row.cost_usd));
  }
  const knownSales = closed.filter((row) => row.pnl_usd !== null);
  const buys = accepted.filter((fill) => fill.side === 'buy');
  const sells = accepted.filter((fill) => fill.side === 'sell');
  const knownVolume = (rows) => rows.reduce((sum, row) => sum + (priced(row.usd) ?? 0), 0);
  const coverage = {
    source: 'observed_confirmed_settlements', accounting_basis: 'observed_fifo_matches',
    economics_complete: false, history_complete: historyComplete === true && !truncated,
    truncated, retained_fills: observations.length, accepted_fills: accepted.length,
    duplicate_fills: duplicateFills, excluded_fills: Object.values(exclusions).reduce((a, b) => a + b, 0), exclusions,
    priced_sales: knownSales.length, unknown_cost_or_proceeds_sales: closed.length - knownSales.length,
    from_block: observations.length ? observations[0].block : null, to_block: observations.length ? observations.at(-1).block : null,
    qualifiers: ['matched_observed_cost_not_wallet_profit', 'opening_inventory_unknown', 'transfers_excluded', 'gas_excluded', 'unobserved_venues_excluded', 'open_positions_unvalued'],
  };
  const overview = {
    window: 'observed history', fills: accepted.length, buys: buys.length, sells: sells.length,
    active_traders: traders.size, tokens: new Set(accepted.map((fill) => fill.token.toLowerCase())).size,
    volume: sumKnown(accepted.map((row) => priced(row.usd))), bought: sumKnown(buys.map((row) => priced(row.usd))), sold: sumKnown(sells.map((row) => priced(row.usd))),
    known_volume: knownVolume(accepted), known_bought: knownVolume(buys), known_sold: knownVolume(sells),
    unpriced_fills: accepted.filter((fill) => priced(fill.usd) === null).length,
    realized_pnl: sumKnown(closed.map((row) => row.pnl_usd)), matched_pnl_usd: sumKnown(closed.map((row) => row.matched_pnl_usd).filter(finite)),
    unrealized_pnl: null, net_pnl: null, open_bags: positions.length,
    open_cost: sumKnown(positions.map((row) => row.cost_usd)), open_value: null, unpriced_bags: positions.length,
    closed_trades: closed.length, win_rate: closed.length && knownSales.length === closed.length ? knownSales.filter((row) => row.pnl_usd > 0).length / closed.length : null,
    biggest_win: [...knownSales].sort((a, b) => b.pnl_usd - a.pnl_usd).find((row) => row.pnl_usd > 0) ?? null,
    biggest_buy: [...buys].filter((row) => priced(row.usd) !== null).sort((a, b) => b.usd - a.usd)[0] ?? null,
    coverage,
  };
  return { traders: [...traders.values()], closed: closed.reverse(), positions, overview, coverage };
}
