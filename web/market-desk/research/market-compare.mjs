// Cross-venue comparisons (2026-11-08), built on readers passed in (no source imports): one asset's lending rates on
// Aave and Morpho, a perpetual's mark against spot on Coinbase and Binance, and the modeled round-trip cost of a perp
// position (fees, book walk and funding). Every figure is a snapshot; each venue fails on its own and says so.
const round = (v, d = 4) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);
const failure = (venue, r) => ({ venue, error: String(r.reason?.message || r.reason).slice(0, 160) });
// Hyperliquid's base-tier perp fees from its fee schedule as known when this was written (0.045% taker, 0.015% maker;
// not re-checked live). Volume tiers, staking and referral discounts lower them; pass taker_fee_bps for your own.
export const HYPERLIQUID_BASE_FEES = Object.freeze({ taker_bps: 4.5, maker_bps: 1.5 });

export function createMarketCompare({ aave, morpho, hyperliquidPerps, coinbase, binance, now = () => Date.now() }) {
  async function compareLending({ asset = 'USDC', chains = ['ethereum', 'base', 'arbitrum'], min_supply_usd = 1_000_000 } = {}) {
    const symbol = String(asset).trim().toUpperCase(), list = [].concat(chains).map(c => String(c).toLowerCase());
    const [a, ...m] = await Promise.allSettled([aave.reserves({ chains: list, asset: symbol, min_supply_usd, limit: 50 }), ...list.map(chain => morpho.markets({ chain, loan: symbol, min_supply_usd, limit: 20 }))]);
    const rows = [...(a.value?.reserves || []).filter(r => !r.paused).map(r => ({ protocol: 'Aave v3', chain: r.chain, market: r.market, collateral: 'any listed', supply_usd: r.supply_usd, supply_apy: r.supply_apy, borrow_apy: r.borrow_apy, utilization: r.utilization, usable: !r.frozen && r.borrowing === 'ENABLED', flags: [r.frozen && 'frozen', r.borrowing !== 'ENABLED' && 'borrowing off'].filter(Boolean) })),
      ...m.flatMap(r => (r.value?.markets || []).map(x => ({ protocol: 'Morpho', chain: r.value.chain, market: x.market_id, collateral: x.collateral, supply_usd: x.supply_usd, supply_apy: x.supply_apy, borrow_apy: x.borrow_apy, utilization: x.utilization, usable: x.rate_meaningful !== false, flags: x.flags || [] })))]
      .filter(r => Number.isFinite(r.supply_apy) || Number.isFinite(r.borrow_apy));
    const usable = rows.filter(r => r.usable), best = (key, dir) => usable.filter(r => Number.isFinite(r[key])).sort((x, y) => dir * (y[key] - x[key]))[0] ?? null;
    const errors = [a.status === 'rejected' && failure('aave', a), ...m.map((r, i) => r.status === 'rejected' && failure(`morpho ${list[i]}`, r))].filter(Boolean);
    return { kind: 'lending_compare', source: 'Aave v3 and Morpho public APIs', asset: symbol, chains: list, observed_at: Math.floor(now() / 1000), rows: rows.sort((x, y) => (y.supply_usd ?? 0) - (x.supply_usd ?? 0)).slice(0, 40),
      best_supply: best('supply_apy', 1), cheapest_borrow: best('borrow_apy', -1), errors,
      note: 'Variable rates before incentives. Aave rates are per reserve (any listed collateral); Morpho rates are per isolated market with one collateral, and depositors usually reach them through vaults with their own fees. Thin, fully borrowed, frozen or paused markets are listed but never chosen as best.' };
  }

  async function basisCheck({ coin = 'BTC' } = {}) {
    const c = String(coin).trim().toUpperCase();
    const [perp, cb, bn, fund] = await Promise.allSettled([hyperliquidPerps.openInterest({ coin: c }), coinbase.ticker({ product: `${c}-USD` }), binance.bookTicker({ symbol: `${c}USDT` }), hyperliquidPerps.funding({ coin: c, days: 1 })]);
    if (perp.status === 'rejected') throw new Error(`Hyperliquid: ${perp.reason?.message || perp.reason}`);
    const mark = perp.value.mark_price, spots = [['Coinbase', `${c}-USD`, cb], ['Binance', `${c}USDT`, bn]].filter(([, , r]) => r.status === 'fulfilled' && Number.isFinite(r.value.price))
      .map(([venue, symbol, r]) => ({ venue, symbol, price: r.value.price, bid: r.value.bid ?? null, ask: r.value.ask ?? null, basis_bps: round((mark / r.value.price - 1) * 1e4, 2) }));
    const hourly = fund.value?.current?.rate ?? perp.value.funding;
    return { kind: 'basis_check', source: 'Hyperliquid, Coinbase and Binance public data', coin: c, observed_at: Math.floor(now() / 1000), perp: { venue: 'Hyperliquid', mark, oracle: perp.value.oracle_price, premium: perp.value.premium }, spot: spots,
      oracle_basis_bps: Number.isFinite(perp.value.oracle_price) ? round((mark / perp.value.oracle_price - 1) * 1e4, 2) : null, funding_hourly: hourly, funding_annualized: Number.isFinite(hourly) ? round(hourly * 8760) : null,
      errors: [cb.status === 'rejected' && failure('coinbase', cb), bn.status === 'rejected' && failure('binance', bn)].filter(Boolean),
      note: 'Basis = perp mark / spot − 1, in basis points, from snapshots taken a moment apart; Binance quotes USDT, not USD. A perp has no expiry, so funding, not the basis, is what a held position pays.' };
  }

  async function trueCost({ coin = 'BTC', side = 'long', notional_usd = 10_000, hold_hours = 24, taker_fee_bps = HYPERLIQUID_BASE_FEES.taker_bps } = {}) {
    const c = String(coin).trim().toUpperCase(), size = Math.min(Math.max(Number(notional_usd) || 0, 10), 50_000_000), hours = Math.min(Math.max(Number(hold_hours) || 0, 0), 24 * 365);
    if (!['long', 'short'].includes(side)) throw new Error('side must be long or short');
    const [book, fund] = await Promise.all([hyperliquidPerps.book({ coin: c }), hyperliquidPerps.funding({ coin: c, days: 7 })]);
    if (!Number.isFinite(book.mid)) throw new Error(`Hyperliquid shows no two-sided book for ${c}`);
    // Walk the side a market order would take, in USD notional.
    const walk = levels => { let left = size, coins = 0, spent = 0; for (const l of levels) { if (left <= 0) break; const usd = Math.min(left, l.price * l.size); coins += usd / l.price; spent += usd; left -= usd; } return { filled_usd: round(spent, 2), unfilled_usd: round(left, 2), average_price: coins ? spent / coins : null }; };
    const entry = walk(side === 'long' ? book.asks : book.bids), exit = walk(side === 'long' ? book.bids : book.asks);
    const impact = w => (Number.isFinite(w.average_price) ? Math.abs(w.average_price / book.mid - 1) * 1e4 : null);
    const entryBps = impact(entry), exitBps = impact(exit), feeUsd = size * taker_fee_bps / 1e4 * 2;
    const rate = fund.mean_hourly ?? fund.current?.rate ?? 0, fundingUsd = size * rate * hours * (side === 'long' ? 1 : -1);
    const bookUsd = entryBps !== null && exitBps !== null ? size * (entryBps + exitBps) / 1e4 : null, total = bookUsd !== null ? feeUsd + bookUsd + fundingUsd : null;
    return { kind: 'true_cost', source: 'Hyperliquid book and funding', venue: 'hyperliquid', coin: c, side, notional_usd: size, hold_hours: hours, observed_at: Math.floor(now() / 1000), mid: round(book.mid, 6),
      fees: { taker_fee_bps, usd: round(feeUsd, 2), basis: taker_fee_bps === HYPERLIQUID_BASE_FEES.taker_bps ? 'Hyperliquid base tier as last known (not read live), entry and exit' : 'fee you supplied, entry and exit' },
      book: { entry_bps: round(entryBps, 2), exit_bps: round(exitBps, 2), usd: round(bookUsd, 2), entry_unfilled_usd: entry.unfilled_usd, exit_unfilled_usd: exit.unfilled_usd },
      funding: { hourly_rate_used: rate, basis: fund.mean_hourly !== null ? `mean of the last ${fund.history.length} hourly payments` : 'current rate', usd: round(fundingUsd, 2) },
      total_usd: round(total, 2), total_bps: total !== null ? round(total / size * 1e4, 2) : null,
      note: 'Modeled, not quoted: both legs walk today\'s visible top-20 book as market orders (exit assumes the same book), funding assumes the recent mean holds, and fees use the stated tier. Negative funding cost is income. A book that cannot fill the size leaves unfilled USD and no total.' };
  }

  return { compareLending, basisCheck, trueCost };
}
