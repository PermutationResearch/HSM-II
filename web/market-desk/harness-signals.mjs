// Signal rules for the paper-trading harness. Pure functions over the point-in-time store at time `at`.
// Each returns { proposals, notes }: proposals are buy/sell intents with the observation ids they used; notes explain
// why a rule could not evaluate (missing or stale data is reported, never replaced by an assumption).
import { etClock } from './harness-market.mjs';

export const SIGNAL_REGISTRY = Object.freeze({
  sunday_reopen_futures: { status: 'forward-testing', role: 'entry+exit',
    evidence: 'Test 3: futures-implied reopen jump vs actual 60 min jump corr 0.70-0.74, direction 13/16 when |expected| >= 0.30%; only 7-8 weekends' },
  after_hours_drop_exit: { status: 'forward-testing', role: 'exit',
    evidence: 'Test 1b: exiting after an after-hours drop >= 3% saved +0.96% mean vs holding to the open, 66% after 0.30% cost (stock proxy, 105 nights)' },
  momentum_6_1: { status: 'forward-testing', role: 'entry+exit',
    evidence: 'Test 5: 6-1 top quintile Sharpe 1.42 vs universe 1.29, beat 36/54 months; survivorship-biased universe' },
  thelma_veto: { status: 'unvalidated', role: 'veto', evidence: 'Thelma publishes no score history; forward-test only' },
});

const DAY = 86_400;
const minutesAgo = (at, clock, targetMin) => at - (clock.minutes - targetMin) * 60;

/** Latest observation in the lookback whose New York time matches `pred`, known at `at`. */
function lastWhere(store, kind, key, at, lookbackS, pred) {
  const rows = store.history(kind, key, at, at - lookbackS).filter(o => pred(etClock(o.observed_at), o));
  return rows.at(-1) ?? null;
}

export function sundayReopen({ store, at, config, positions, pools }) {
  const cfg = config.signals.sunday_reopen_futures, clock = etClock(at), proposals = [], notes = [];
  if (!cfg.enabled) return { proposals, notes };
  for (const [symbol, pos] of positions) {
    if (pos.signal !== 'sunday_reopen_futures') continue;
    const due = at - pos.opened_at >= 3 * 3600 || !(clock.dow === 0 && clock.minutes < cfg.exit_after_min);
    if (due) proposals.push({ signal: 'sunday_reopen_futures', symbol, side: 'sell', reason: 'reopen holding window ended', inputs: [] });
  }
  if (clock.dow !== 0 || clock.minutes < cfg.window_start_min || clock.minutes > cfg.window_end_min) return { proposals, notes };
  for (const [symbol, future] of Object.entries(config.futures_map)) {
    const pool = pools.find(p => p.symbol === symbol);
    if (!pool) continue;
    const futNow = store.asOf('futures', future, at);
    const futFri = lastWhere(store, 'futures', future, at, 3.5 * DAY, c => c.dow === 5 && c.minutes <= 17 * 60);
    const dexNow = store.asOf('pool', symbol, at);
    const dexFri = lastWhere(store, 'pool', symbol, at, 3.5 * DAY, c => c.dow === 5 && c.minutes >= 19 * 60 && c.minutes <= 20 * 60);
    const missing = [!futNow?.fresh && `${future} futures price not fresh`,
      futNow && etClock(futNow.observed_at).dow !== 0 && `${future} has no Sunday bar yet`,
      !futFri && `${future} Friday 17:00 close not in store`, !dexNow?.fresh && `${symbol} pool state not fresh`,
      !dexFri && `${symbol} Friday 19:00-20:00 pool price not in store`].filter(Boolean);
    if (missing.length) { notes.push({ signal: 'sunday_reopen_futures', symbol, status: 'unavailable', reasons: missing }); continue; }
    const futMove = (futNow.value.close / futFri.value.close - 1) * 100;
    const dexMove = (dexNow.value.mid / dexFri.value.mid - 1) * 100;
    const expected = cfg.beta * futMove - dexMove;
    const threshold = Math.max(cfg.min_expected_pct, cfg.fee_multiple * dexNow.value.fee_bps / 100);
    const detail = { futures: future, futures_move_pct: futMove, dex_weekend_move_pct: dexMove, expected_jump_pct: expected, threshold_pct: threshold };
    const inputs = [futNow.id, futFri.id, dexNow.id, dexFri.id];
    const held = positions.get(symbol);
    if (expected >= threshold && !held) proposals.push({ signal: 'sunday_reopen_futures', symbol, side: 'buy', target_pct: cfg.position_pct,
      reason: `futures imply +${expected.toFixed(2)}% at the 20:00 reopen (threshold ${threshold.toFixed(2)}%)`, inputs, detail, weekend: true });
    else if (expected <= -threshold && held) proposals.push({ signal: 'sunday_reopen_futures', symbol, side: 'sell',
      reason: `futures imply ${expected.toFixed(2)}% at the reopen; exit held position`, inputs, detail, weekend: true });
    else notes.push({ signal: 'sunday_reopen_futures', symbol, status: 'no_trade', reasons: [`expected ${expected.toFixed(2)}% within ±${threshold.toFixed(2)}%`], inputs, detail });
  }
  return { proposals, notes };
}

export function afterHoursDropExit({ store, at, config, positions }) {
  const cfg = config.signals.after_hours_drop_exit, clock = etClock(at), proposals = [], notes = [];
  if (!cfg.enabled || clock.dow < 1 || clock.dow > 5 || clock.minutes < cfg.window_start_min || clock.minutes > cfg.window_end_min) return { proposals, notes };
  const t16 = minutesAgo(at, clock, 16 * 60);
  for (const [symbol] of positions) {
    const close = lastWhere(store, 'quote', symbol, at, (clock.minutes - 15 * 60 - 50) * 60,
      (c, o) => c.date === clock.date && c.minutes >= 15 * 60 + 55 && c.minutes <= 16 * 60 && o.value.mid > 0);
    const now = store.asOf('quote', symbol, at);
    const earlier = lastWhere(store, 'quote', symbol, at - cfg.confirm_minutes * 60, (at - t16) + 120,
      (c, o) => c.date === clock.date && c.minutes >= 16 * 60 && o.value.mid > 0);
    const missing = [!close && 'no 15:55-16:00 quote in store for today', !(now?.fresh && now.value.mid > 0) && 'current quote not fresh',
      !earlier && `no after-hours quote at least ${cfg.confirm_minutes} min old`].filter(Boolean);
    if (missing.length) { notes.push({ signal: 'after_hours_drop_exit', symbol, status: 'unavailable', reasons: missing }); continue; }
    const dropNow = (now.value.mid / close.value.mid - 1) * 100, dropEarlier = (earlier.value.mid / close.value.mid - 1) * 100;
    const detail = { close_mid: close.value.mid, drop_now_pct: dropNow, drop_confirm_pct: dropEarlier };
    if (dropNow <= -cfg.drop_pct && dropEarlier <= -cfg.drop_pct) proposals.push({ signal: 'after_hours_drop_exit', symbol, side: 'sell',
      reason: `after-hours drop ${dropNow.toFixed(2)}% held ${cfg.confirm_minutes}+ min (threshold -${cfg.drop_pct}%)`, inputs: [close.id, earlier.id, now.id], detail });
  }
  return { proposals, notes };
}

/** Monthly 6-1 momentum: rank the whole token universe, trade only names with a known fresh pool. */
export function momentumRebalance({ store, at, config, positions, pools, lastRebalanceMonth }) {
  const cfg = config.signals.momentum_6_1, clock = etClock(at), proposals = [], notes = [];
  const due = cfg.enabled && clock.dow >= 1 && clock.dow <= 5 && clock.minutes >= cfg.rebalance_after_min && lastRebalanceMonth !== clock.month;
  if (!due) return { proposals, notes, rebalanced: false };
  const ranked = store.keys('momentum', at, at - 5 * DAY).map(k => store.asOf('momentum', k, at)).filter(o => o?.fresh)
    .sort((a, b) => b.value.m6_1_pct - a.value.m6_1_pct);
  if (ranked.length < 20) {
    notes.push({ signal: 'momentum_6_1', symbol: '*', status: 'unavailable', reasons: [`only ${ranked.length} fresh momentum rows (need 20)`] });
    return { proposals, notes, rebalanced: false };
  }
  const rank = new Map(ranked.map((o, i) => [o.key, i + 1])), n = ranked.length;
  const entryCut = Math.ceil(n * cfg.universe_quantile), exitCut = Math.ceil(n * cfg.exit_quantile);
  for (const [symbol, pos] of positions) {
    if (pos.signal !== 'momentum_6_1') continue;
    const o = store.asOf('momentum', symbol, at), r = rank.get(symbol);
    if (!o?.fresh) { notes.push({ signal: 'momentum_6_1', symbol, status: 'unavailable', reasons: ['held name has no fresh momentum row'] }); continue; }
    if (r > exitCut || (cfg.require_above_ma200 && !o.value.above_ma200)) proposals.push({ signal: 'momentum_6_1', symbol, side: 'sell',
      reason: r > exitCut ? `rank ${r}/${n} fell below the top ${cfg.exit_quantile * 100}%` : 'closed below its 200-day average', inputs: [o.id] });
  }
  const tradable = new Set(pools.map(p => p.symbol));
  // Every eligible top-quintile name in rank order; the runner fills `slots` of them, walking down past names the
  // gates or risk engine refuse (illiquid pool, stale quote), so one bad pool cannot waste the month.
  const picks = ranked.slice(0, entryCut).filter(o => (!cfg.require_above_ma200 || o.value.above_ma200) && tradable.has(o.key));
  const selling = new Set(proposals.map(p => p.symbol));
  const keptMomentum = [...positions].filter(([s, p]) => p.signal === 'momentum_6_1' && !selling.has(s)).length;
  const slots = Math.max(0, cfg.top_n - keptMomentum);
  const skippedNoPool = ranked.slice(0, entryCut).filter(o => !tradable.has(o.key)).map(o => o.key);
  if (skippedNoPool.length) notes.push({ signal: 'momentum_6_1', symbol: '*', status: 'no_trade', reasons: [`top-quintile names without a known USDG pool: ${skippedNoPool.join(' ')}`] });
  for (const o of picks) {
    if (positions.has(o.key)) continue;
    const weight = Math.min(config.limits.max_position_pct, cfg.target_vol_pct / Math.max(o.value.vol_pct, 1) * (100 / cfg.top_n));
    proposals.push({ signal: 'momentum_6_1', symbol: o.key, side: 'buy', target_pct: weight, inputs: [o.id],
      reason: `6-1 momentum rank ${rank.get(o.key)}/${n} (${o.value.m6_1_pct.toFixed(0)}%), above 200-day average, vol ${o.value.vol_pct.toFixed(0)}%`,
      detail: { rank: rank.get(o.key), universe: n, m6_1_pct: o.value.m6_1_pct, vol_pct: o.value.vol_pct } });
  }
  return { proposals, notes, rebalanced: true, slots, universe: n, top_quintile: ranked.slice(0, entryCut).map(o => o.key) };
}

/** Entry gates. Opinion data (Thelma) may veto a buy; stale opinion data is reported as not applied. */
export function entryGates({ store, at, config, symbol, weekend = false }) {
  const vetoes = [], notes = [], inputs = [], L = config.limits;
  const quote = store.asOf('quote', symbol, at), pool = store.asOf('pool', symbol, at);
  if (quote) inputs.push(quote.id);
  if (pool) inputs.push(pool.id);
  if (!quote) vetoes.push('no Robinhood quote in store');
  else {
    if (quote.value.halted) vetoes.push('trading halt');
    if (quote.value.pending_multiplier) vetoes.push(`pending corporate action (multiplier ${quote.value.pending_multiplier})`);
    if (quote.value.asset_status && quote.value.asset_status !== 'ASSET_STATUS_ACTIVE') vetoes.push(`asset status ${quote.value.asset_status}`);
    if (!weekend && !(quote.age_s <= L.quote_max_age_s && quote.value.mid > 0)) vetoes.push(`quote not usable (age ${Math.round(quote.age_s)} s, status ${quote.value.status})`);
  }
  if (!pool?.fresh) vetoes.push('pool state not fresh');
  else if (pool.value.oracle_paused) vetoes.push('token oraclePaused() = true (corporate action in progress)');
  if (!weekend && quote?.value.mid > 0 && quote.age_s <= L.quote_max_age_s && pool?.fresh) {
    // A quote too wide to be a reference (after the extended session it can freeze lopsided, e.g.
    // 237 bps) says nothing about the pool either way: veto it as such instead of reporting a gap.
    const { bid, ask, mid } = quote.value;
    const spread = bid > 0 && ask >= bid ? (ask - bid) / mid * 10_000 : null;
    if (spread !== null && L.max_quote_spread_bps !== undefined && spread > L.max_quote_spread_bps) {
      vetoes.push(`Robinhood quote too wide to compare: spread ${spread.toFixed(0)} bps (limit ${L.max_quote_spread_bps})`);
    } else {
      const gap = (pool.value.mid / quote.value.mid - 1) * 10_000;
      if (Math.abs(gap) > L.max_pool_quote_gap_bps) vetoes.push(`pool ${gap.toFixed(0)} bps from Robinhood quote (limit ${L.max_pool_quote_gap_bps})`);
    }
  }
  const t = config.signals.thelma_veto;
  if (t.enabled) {
    const th = store.asOf('thelma', symbol, at);
    if (!th) notes.push('Thelma: not covered');
    else if (!th.fresh) notes.push(`Thelma: not applied, snapshot ${Math.round(th.age_s / 3600)} h old`);
    else {
      inputs.push(th.id);
      if (t.veto_verdicts.includes(th.value.verdict)) vetoes.push(`Thelma verdict ${th.value.verdict}`);
      const hit = th.value.constraints.filter(c => t.veto_constraints.includes(c));
      if (hit.length) vetoes.push(`Thelma constraint ${hit.join(',')}`);
    }
  }
  return { vetoes, notes, inputs, quote, pool };
}
