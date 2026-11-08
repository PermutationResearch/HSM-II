// Forward-only, paper research monitoring. Never reads paper-account or journal decisions.
import { createHash } from 'node:crypto';
import { entryGates } from './harness-signals.mjs';
import { evaluateOrder } from './harness-risk.mjs';
import { poolReserves, simulateFill } from './harness-market.mjs';
import { DEFAULT_HARNESS_CONFIG as config } from './harness-config.mjs';
import { matchesResearchRule } from './research-rules.mjs';

export function researchFingerprint(report) {
  if (report?.status !== 'exploratory' || !report.selection?.rule) return null;
  return createHash('sha256').update(JSON.stringify([report.symbol, report.generated_at, report.interval, report.selection.rule])).digest('hex');
}

export function monitorResearch(store, report, at) {
  const fingerprint = researchFingerprint(report);
  if (!fingerprint || !Number.isFinite(at) || !Number.isFinite(report.generated_at) || report.generated_at > at || !Number.isFinite(report.interval?.to) || report.interval.to > report.generated_at)
    return null;
  const stateKey = `public_research_forward:${fingerprint}`;
  let state = store.getState(stateKey, null);
  if (!state || state.fingerprint !== fingerprint) {
    state = { fingerprint, started_at: at, last_checked_at: at, next_sample_at: at, checked: 0, firing: 0, skipped: 0,
      closed: 0, wins: 0, gaps: 0, total_return_pct: 0, assumed_fee_trades: 0, pending: null, last_signal: 'waiting_for_new_data', last_signal_at: null };
    store.setState(stateKey, state);
    return state;
  }
  if (at < state.last_checked_at) return state;
  if (at - state.last_checked_at > 300) state.gaps = (state.gaps ?? 0) + 1;
  const publicStore = { asOf(kind, key, time) {
    const row = store.asOf(kind, key, time);
    const source = kind === 'quote' ? 'robinhood/rhj/prices' : kind === 'pool' ? 'robinhood-chain/eth_call' : kind === 'stock_flow_15m' ? 'market-desk/stocks/flow' : null;
    return row && source && row.source === source && row.fetched_at > state.started_at && row.fetched_at <= time
      && row.observed_at > state.started_at && row.observed_at <= time ? row : null;
  } };
  const symbol = report.symbol, horizon = 3600;
  if (state.pending && at >= state.pending.due_at) {
    const exit = publicStore.asOf('pool', symbol, at);
    if (at <= state.pending.due_at + 120 && exit?.fresh && exit.value.token === state.pending.token
        && exit.value.pool === state.pending.pool && !exit.value.oracle_paused) {
      try {
        const reserves = poolReserves({ sqrtPriceX96: exit.value.sqrt_price_x96, liquidity: exit.value.liquidity, token: exit.value.token });
        if (!reserves) throw new Error('missing reserves');
        const fill = simulateFill(reserves, { side: 'sell', qty: state.pending.qty, feeBps: exit.value.fee_bps });
        const result = (fill.usd / state.pending.usd - 1) * 100;
        if (!Number.isFinite(result)) throw new Error('invalid return');
        state.closed++; state.total_return_pct += result; if (result > 0) state.wins++;
        if (state.pending.assumed_fee || !exit.value.fee_source || exit.value.fee_source.startsWith('assumed')) state.assumed_fee_trades++;
      } catch { state.skipped++; }
    } else state.skipped++;
    state.pending = null;
  }
  if (!state.pending && at >= state.next_sample_at) {
    state.next_sample_at = at + horizon;
    state.last_signal_at = at;
    const cfg = { ...config, signals: { ...config.signals, thelma_veto: { ...config.signals.thelma_veto, enabled: false } } };
    const gates = entryGates({ store: publicStore, at, config: cfg, symbol });
    const quote = gates.quote, pool = gates.pool;
    const flow = publicStore.asOf('stock_flow_15m', symbol, at);
    const needsFlow = (report.selection.rule.conditions ?? [report.selection.rule]).some(c => c.feature === 'estimated_flow_15m_usd');
    const usableFlow = flow?.fresh && flow.value.token?.toLowerCase() === pool?.value.token?.toLowerCase() && Number.isFinite(flow.value.net_usd);
    if ((needsFlow && !usableFlow) || gates.vetoes.length || !quote?.fresh || !pool?.fresh || !(quote.value.mid > 0) || !(pool.value.mid > 0)
        || !quote.value.token || quote.value.token.toLowerCase() !== pool.value.token?.toLowerCase()) {
      state.skipped++; state.last_signal = 'unavailable';
    } else {
      const reserves = poolReserves({ sqrtPriceX96: pool.value.sqrt_price_x96, liquidity: pool.value.liquidity, token: pool.value.token });
      const features = { pool_quote_gap_bps: (pool.value.mid / quote.value.mid - 1) * 10000, virtual_usd_reserve: reserves?.usdReserve, estimated_flow_15m_usd: usableFlow ? flow.value.net_usd : null };
      const firing = matchesResearchRule(report.selection.rule, features);
      state.checked++; state.last_signal = firing ? 'firing' : 'not_firing';
      if (firing) {
        state.firing++;
        const portfolio = { cash: 100000, equity: 100000, gross_value: 0, peak_equity: 100000, day_start_equity: 100000, positions: new Map() };
        try {
          const order = evaluateOrder({ proposal: { signal: 'research', symbol, side: 'buy', target_pct: 5 }, portfolio, pool, limits: config.limits, at });
          if (order.status !== 'approved') state.skipped++;
          else state.pending = { due_at: at + horizon, token: pool.value.token, pool: pool.value.pool, qty: order.preview.qty, usd: order.usd,
            assumed_fee: !pool.value.fee_source || pool.value.fee_source.startsWith('assumed') };
        } catch { state.skipped++; }
      }
    }
  }
  state.last_checked_at = at;
  store.setState(stateKey, state);
  return state;
}
