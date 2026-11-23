// Replay fixed-size paper fills against one shared cash balance. Valuations are
// recorded only when flat: the source does not contain an intratrade price path.
import { prepare } from './common-engine.mjs';

export function replayTrenchesPortfolio(dataset, request) {
  if (dataset.product !== 'trenches') throw new Error('Trenches dataset required');
  const { features, alternatives, split, holdout_end = null, evaluated_at } = request;
  const rows = prepare(dataset, features, evaluated_at).rows.filter(row =>
    row.at >= split && (holdout_end === null || (row.at < holdout_end && row.outcome_end < holdout_end)));
  const initial = 100000;
  return {
    schema: 'trenches-settled-portfolio/v1', initial_cash_usd: initial,
    note: 'Shared cash with fixed-size modeled fills. Cash is released when the outcome is available; equity is sampled only then. Intratrade losses and drawdown are not measured. Gas and latency are excluded.',
    alternatives: alternatives.map(({ name, rule }) => {
      let cash = initial, busyUntil = -Infinity, peak = initial, skipped = 0;
      const points = [{ at: split, equity: initial, drawdown_pct: 0 }];
      for (const row of rows) {
        if (!rule.every(c => Number.isFinite(row.values[c.id]) && (c.op === '>' ? row.values[c.id] > c.value : row.values[c.id] <= c.value))) continue;
        if (row.at < busyUntil || !Number.isFinite(row.notional_usd) || row.notional_usd <= 0 || !Number.isFinite(row.pnl_usd) || row.pnl_usd < -row.notional_usd || cash < row.notional_usd) { skipped++; continue; }
        cash += row.pnl_usd;
        busyUntil = row.outcome_at;
        peak = Math.max(peak, cash);
        points.push({ at: row.outcome_at, equity: cash, drawdown_pct: (cash / peak - 1) * 100 });
      }
      const trades=points.length-1;
      return { name, trades, skipped, points, summary: {
        net_pnl_usd:trades?cash-initial:null,
        return_pct:trades?(cash/initial-1)*100:null,
        max_drawdown_pct:trades?Math.min(...points.map(point=>point.drawdown_pct)):null,
        profitable_trades:trades?points.slice(1).filter((point,i)=>point.equity>points[i].equity).length:null,
      } };
    }),
  };
}
