// Independent, fixed-horizon research over public quote and pool observations only.
// Each simulated trade starts with the same hypothetical account; this is not a portfolio replay.
import { entryGates } from './harness-signals.mjs';
import { evaluateOrder } from './harness-risk.mjs';
import { poolReserves, simulateFill, FILL_MODEL } from './harness-market.mjs';
import { DEFAULT_HARNESS_CONFIG as config } from './harness-config.mjs';
import { RESEARCH_RULES, matchesResearchRule, validCustomResearchRule, validSensitivitySpec } from './research-rules.mjs';

const HORIZON = 3600, MIN_TRADES = 10;
const mean = values => values.length ? values.reduce((a, b) => a + b, 0) / values.length : null;

export function researchRules(store, symbol, { from, to, rule = null, sensitivity = null, split: requestedSplit = null, embargo_seconds = 0, onSamples = null }) {
  if (!/^[A-Z0-9.\-]{1,16}$/.test(symbol) || !Number.isFinite(from) || !Number.isFinite(to) || from >= to)
    throw new TypeError('Expected a symbol and a valid from/to interval in Unix seconds');
  if (rule !== null && !validCustomResearchRule(rule)) throw new TypeError('Invalid research rule');
  if (sensitivity !== null && (!validSensitivitySpec(sensitivity) || rule !== null)) throw new TypeError('Invalid sensitivity specification');
  const split = requestedSplit ?? from + (to - from) * 0.8;
  if (!Number.isFinite(split) || split <= from || split >= to || !Number.isSafeInteger(embargo_seconds) || embargo_seconds < 0 || split - embargo_seconds <= from)
    throw new TypeError('Invalid holdout split or embargo');
  // The supplied adapter reads only observations, not decisions, positions, or account state.
  const times = store.poolTimes(symbol, from, to);
  const samples = [], excluded = { gate: 0, missing_exit: 0, risk: 0, malformed: 0 };
  let next = from;
  const researchConfig = { ...config, signals: { ...config.signals, thelma_veto: { ...config.signals.thelma_veto, enabled: false } } };
  for (const at of times) {
    if (at < next || at + HORIZON > to || (at < split && at + HORIZON >= split - embargo_seconds)) continue;
    next = at + HORIZON;
    try {
      const gates = entryGates({ store, at, config: researchConfig, symbol });
      if (gates.vetoes.length || !gates.quote?.fresh || !gates.pool?.fresh || !(gates.quote.value.mid > 0) || !(gates.pool.value.mid > 0) || !gates.quote.value.token || gates.quote.value.token.toLowerCase() !== gates.pool.value.token?.toLowerCase()) { excluded.gate++; continue; }
      const exit = store.asOf('pool', symbol, at + HORIZON);
      if (!exit?.fresh || exit.value.token !== gates.pool.value.token || exit.value.pool !== gates.pool.value.pool || exit.value.oracle_paused) { excluded.missing_exit++; continue; }
      const proposal = { signal: 'research', symbol, side: 'buy', target_pct: 5 };
      const portfolio = { cash: 100000, equity: 100000, gross_value: 0, peak_equity: 100000, day_start_equity: 100000, positions: new Map() };
      const approval = evaluateOrder({ proposal, portfolio, pool: gates.pool, limits: config.limits, at });
      if (approval.status !== 'approved') { excluded.risk++; continue; }
      const reserves = poolReserves({ sqrtPriceX96: exit.value.sqrt_price_x96, liquidity: exit.value.liquidity, token: exit.value.token });
      if (!reserves) { excluded.missing_exit++; continue; }
      const sell = simulateFill(reserves, { side: 'sell', qty: approval.preview.qty, feeBps: exit.value.fee_bps });
      const entryReserves = poolReserves({ sqrtPriceX96: gates.pool.value.sqrt_price_x96, liquidity: gates.pool.value.liquidity, token: gates.pool.value.token });
      if (!entryReserves) { excluded.malformed++; continue; }
      const flow = store.asOf('stock_flow_15m', symbol, at);
      const flowValue = flow?.fresh && flow.value.token?.toLowerCase() === gates.pool.value.token.toLowerCase() && Number.isFinite(flow.value.net_usd) ? flow.value.net_usd : null;
      samples.push({ at, notional_usd: approval.usd, estimated_flow_15m_usd: flowValue, pool_quote_gap_bps: (gates.pool.value.mid / gates.quote.value.mid - 1) * 10000, virtual_usd_reserve: entryReserves.usdReserve, pnl_usd: sell.usd - approval.usd,
        return_pct: (sell.usd / approval.usd - 1) * 100, assumed_fee: [gates.pool.value.fee_source, exit.value.fee_source].some(source => !source || source.startsWith('assumed')) });
    } catch { excluded.malformed++; }
  }
  if (onSamples) onSamples(samples);
  const train = samples.filter(s => s.at + HORIZON < split - embargo_seconds), holdout = samples.filter(s => s.at >= split);
  const stats = values => {
    let equity = 100000, peak = equity, maxDrawdown = 0;
    for (const sample of values) { equity += sample.pnl_usd; peak = Math.max(peak, equity); maxDrawdown = Math.max(maxDrawdown, (peak - equity) / peak * 100); }
    return { trades: values.length, mean_return_pct: mean(values.map(s => s.return_pct)),
      win_rate: values.length ? values.filter(s => s.return_pct > 0).length / values.length : null,
      max_drawdown_pct: values.length ? maxDrawdown : null };
  };
  const labelStats = values => ({ samples: values.length, positive: values.filter(s => s.return_pct > 0).length,
    positive_rate: values.length ? values.filter(s => s.return_pct > 0).length / values.length : null });
  const candidates = (sensitivity !== null ? [] : rule === null ? RESEARCH_RULES : [rule]).map((rule, id) => ({ id, rule, train: stats(train.filter(s => matchesResearchRule(rule, s))) }))
    .filter(item => rule !== null || item.train.trades >= MIN_TRADES).sort((a, b) => (b.train.mean_return_pct ?? -Infinity) - (a.train.mean_return_pct ?? -Infinity) || a.id - b.id)
    .slice(0, 10).map(item => ({ ...item, holdout: stats(holdout.filter(s => matchesResearchRule(item.rule, s))) }));
  const selected = candidates[0];
  const grid = sensitivity && { x: sensitivity.x, y: sensitivity.y ?? null,
    cells: (sensitivity.y?.thresholds ?? [null]).map(y => sensitivity.x.thresholds.map(x => {
      const conditions = [{ feature: sensitivity.x.feature, op: sensitivity.x.op, value: x }];
      if (sensitivity.y) conditions.push({ feature: sensitivity.y.feature, op: sensitivity.y.op, value: y });
      return stats(train.filter(sample => matchesResearchRule({ conditions }, sample)));
    })) };
  return { schema: 'market-desk-research/v1', status: (grid ? grid.cells.some(row => row.some(cell => cell.trades >= MIN_TRADES)) : selected && selected.train.trades >= MIN_TRADES) ? 'exploratory' : 'insufficient_data', forward_status: 'not_started', symbol,
    generated_at: Math.floor(Date.now() / 1000), interval: { from, to, split, embargo_seconds, horizon_seconds: HORIZON },
    coverage: { pool_observations: times.length, eligible_samples: samples.length, training_samples: train.length, holdout_samples: holdout.length, assumed_fee_trades: samples.filter(s => s.assumed_fee).length, excluded },
    selection: selected ?? null, catalog: candidates, ...(grid ? { sensitivity: grid } : {}),
    feature_coverage: { pool_quote_gap_bps: 'available', virtual_usd_reserve: 'available', buy_sell_flow: { available_samples: samples.filter(s => Number.isFinite(s.estimated_flow_15m_usd)).length, basis: 'estimated observed swap legs, sampled chain' }, concentration: 'unavailable: no point-in-time concentration feature recorded' },
    baseline: { train: stats(train), holdout: stats(holdout) },
    label_stats: { definition: 'A positive label is an independent one-hour hypothetical round trip with net modeled return greater than zero.', train: labelStats(train), holdout: labelStats(holdout) },
    method: { candidates_tested: sensitivity ? sensitivity.x.thresholds.length * (sensitivity.y?.thresholds.length ?? 1) : rule === null ? RESEARCH_RULES.length : 1, min_training_trades: MIN_TRADES, starting_cash_usd: 100000, position_pct: 5,
      fill_model: FILL_MODEL, thelma_veto: 'not applied; public market data only', execution: 'independent hypothetical round trips; one-hour horizon, no shared portfolio; drawdown is a fixed-$100k cumulative-P&L proxy',
      limitations: 'Pool fees and modeled price impact included; tick crossings, gas, latency and execution are not modeled. Holdout is exploratory if inspected repeatedly. No live performance is established.' } };
}
