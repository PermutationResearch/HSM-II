// Hard risk rules for the paper-trading harness. Deterministic; an agent can propose, only these rules size.
// Exits are allowed whenever a fresh pool price exists (risk reduction is never blocked by opinion or budget rules).
import { etClock, poolReserves, maxBuyUsd, simulateFill } from './harness-market.mjs';

/**
 * @param proposal  { signal, symbol, side, target_pct?, weekend? }
 * @param portfolio { cash, equity, peak_equity, day_start_equity, gross_value, positions: Map(symbol -> { qty, value, signal }) }
 * @param pool      fresh pool observation (value has sqrt_price_x96, liquidity, token, fee_bps)
 * @returns { status: 'approved' | 'rejected', side, usd?, qty?, reasons, preview? }
 */
export function evaluateOrder({ proposal, portfolio, pool, limits: L, at }) {
  const reasons = [], held = portfolio.positions.get(proposal.symbol);
  if (!pool?.fresh) return { status: 'rejected', side: proposal.side, reasons: ['no fresh pool state to price the order'] };
  const reserves = poolReserves({ sqrtPriceX96: pool.value.sqrt_price_x96, liquidity: pool.value.liquidity, token: pool.value.token });
  if (!reserves) return { status: 'rejected', side: proposal.side, reasons: ['pool has no in-range liquidity'] };
  const feeBps = pool.value.fee_bps;

  if (proposal.side === 'sell') {
    if (!held || !(held.qty > 0)) return { status: 'rejected', side: 'sell', reasons: ['no position to sell'] };
    const preview = simulateFill(reserves, { side: 'sell', qty: held.qty, feeBps });
    if (preview.impact_bps > L.max_impact_bps) reasons.push(`exit impact ${preview.impact_bps.toFixed(0)} bps exceeds ${L.max_impact_bps} bps; exiting anyway (risk reduction)`);
    return { status: 'approved', side: 'sell', qty: held.qty, reasons, preview };
  }

  if (proposal.side !== 'buy') return { status: 'rejected', side: proposal.side, reasons: [`unknown side ${proposal.side}`] };
  if (held) return { status: 'rejected', side: 'buy', reasons: [`already held (opened by ${held.signal})`] };
  if (portfolio.equity <= portfolio.peak_equity * (1 - L.max_drawdown_pct / 100))
    return { status: 'rejected', side: 'buy', reasons: [`drawdown kill switch: equity ${portfolio.equity.toFixed(0)} is ${L.max_drawdown_pct}%+ below peak ${portfolio.peak_equity.toFixed(0)}`] };
  if (portfolio.equity <= portfolio.day_start_equity * (1 - L.max_daily_loss_pct / 100))
    return { status: 'rejected', side: 'buy', reasons: [`daily loss limit ${L.max_daily_loss_pct}% reached`] };
  const { minutes } = etClock(at);
  const blocked = (L.blocked_entry_windows_min ?? []).find(([a, b]) => minutes >= a && minutes <= b);
  if (blocked && !proposal.weekend) return { status: 'rejected', side: 'buy', reasons: ['entry blocked during a session switch (15:58-16:02 / 19:58-20:02 ET)'] };

  const caps = [
    { label: 'signal target', usd: portfolio.equity * (proposal.target_pct ?? 0) / 100 },
    { label: 'max position', usd: portfolio.equity * L.max_position_pct / 100 },
    { label: 'gross exposure', usd: portfolio.equity * L.max_gross_pct / 100 - portfolio.gross_value },
    { label: 'cash', usd: portfolio.cash },
    { label: 'max order (virtual-reserve fill model)', usd: L.max_order_usd ?? Infinity },
    { label: `pool impact ${L.max_impact_bps} bps`, usd: maxBuyUsd(reserves, feeBps, L.max_impact_bps) },
  ];
  const binding = caps.reduce((a, b) => (b.usd < a.usd ? b : a));
  const usd = Math.max(0, binding.usd);
  if (usd < L.min_order_usd) return { status: 'rejected', side: 'buy', reasons: [`${binding.label} limits the order to $${usd.toFixed(0)} (< $${L.min_order_usd} minimum)`] };
  const preview = simulateFill(reserves, { side: 'buy', usd, feeBps });
  reasons.push(`sized by ${binding.label}: $${usd.toFixed(0)}`);
  if (pool.value.fee_source?.startsWith('assumed')) reasons.push(`fee ${feeBps} bps is an assumption (${pool.value.fee_source})`);
  return { status: 'approved', side: 'buy', usd, reasons, preview };
}
