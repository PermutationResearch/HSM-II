// Bitview on-chain series (2026-11-09): Bitcoin chain metrics from bitview.space, the hosted Bitcoin Research Kit
// (github.com/bitcoinresearchkit/mono, MIT; the API publishes no terms of service and meters requests by weight).
// Alpha Lab's on-chain breakdowns carry BRK ids ("brk_rcap_age_1y_2y"), so each Alpha Lab metric is rebuilt here as a
// recipe over Bitview series: one series, a sum across cohorts, or a stated formula. Measured on 2026-11-09 against
// Bitview's own totals: age-cohort supply, realized cap and market value sum to the totals exactly; SOPR rebuilt
// from value destroyed and net realized P/L matched within 0.0005%; wallet-size cohorts hold 99.987% of supply (the
// rest sits in outputs with no address). Values are dated by Bitview's own date series (index 0 is 2009-01-01).
// Metrics that need entity clustering (exchange and miner balances, entity counts) or a proprietary formula have no
// recipe and say so; nothing is approximated.
const BASE = 'https://bitview.space/api/series';

// Alpha Lab age bands as sums of Bitview's finer bands; every edge lines up.
const AGE = { '24h': ['under_1h', '1h_to_1d'], '1d_1w': ['1d_to_1w'], '1w_1m': ['1w_to_1m'], '1m_3m': ['1m_to_2m', '2m_to_3m'], '3m_6m': ['3m_to_4m', '4m_to_5m', '5m_to_6m'], '6m_12m': ['6m_to_9m', '9m_to_1y'], '1y_2y': ['1y_to_18m', '18m_to_2y'], '2y_3y': ['2y_to_3y'], '3y_5y': ['3y_to_4y', '4y_to_5y'], '5y_7y': ['5y_to_6y', '6y_to_7y'], '7y_10y': ['7y_to_8y', '8y_to_10y'], 'more_10y': ['10y_to_12y', '12y_to_15y', 'over_15y'] };
// Wallet-size bands (BTC held by an address) as Bitview balance cohorts.
const WS = { less_0001: ['1_to_10_sats', '10_to_100_sats', '100_to_1k_sats', '1k_to_10k_sats', '10k_to_100k_sats'], '0001_001': ['100k_to_1m_sats'], '001_01': ['1m_to_10m_sats'], '01_1': ['10m_to_100m_sats'], '1_10': ['1_to_10_btc'], '10_100': ['10_to_100_btc'], '100_1k': ['100_to_1k_btc'], '1k_10k': ['1k_to_10k_btc'], '10k_100k': ['10k_to_100k_btc'], above_100k: ['over_100k_btc'] };
// Unrealized P/L bands where Alpha Lab's edges coincide with Bitview's 10% steps; its Fibonacci loss edges do not.
const PNL = { '10_0_0_pct': ['loss_0_to_10_percent'], '0_20_pct': ['profit_0_to_10_percent', 'profit_10_to_20_percent'], '20_40_pct': ['profit_20_to_30_percent', 'profit_30_to_40_percent'], '40_60_pct': ['profit_40_to_50_percent', 'profit_50_to_60_percent'], '60_100_pct': ['profit_60_to_70_percent', 'profit_70_to_80_percent', 'profit_80_to_90_percent', 'profit_90_to_100_percent'], '100_300_pct': ['profit_100_to_200_percent', 'profit_200_to_300_percent'], 'more_300_pct': ['profit_300_to_500_percent', 'profit_500_to_1000_percent', 'profit_over_1000_percent'] };
const COHORTS = { age: [AGE, 'age_'], ws: [WS, 'balance_'], pnl: [PNL, ''], lthsth: [{ lth: ['lth'], sth: ['sth'] }, ''] };
// The whole-chain series for each cohort part (cohort "aggregated").
const TOTAL = { supply: 'circulating_supply', supply_usd: 'market_cap', supply_share: null };

const sum = parts => vals => { let s = 0; for (const p of parts) { const v = vals[p]; if (!Number.isFinite(v)) return null; s += v; } return s; };
const div = (a, b, scale = 1) => vals => { const x = a(vals), y = b(vals); return x === null || y === null || y === 0 ? null : x / y * scale; };

/** The recipe for one cohort measure: the Bitview series it reads and how they combine, or null. */
function cohortRecipe(measure, dim, cohort) {
  const [table, prefix] = COHORTS[dim] || [];
  if (!table) return null;
  // Flows Bitview does not publish for a cohort family (measured against its catalog, 2026-11-09).
  if ((dim === 'ws' && ['sopr', 'svprofit', 'svloss'].includes(measure)) || (dim === 'pnl' && ['rprofit', 'rloss', 'sv', 'svprofit', 'svloss', 'sopr'].includes(measure))) return cohort === 'aggregated' && dim === 'pnl' && measure !== 'svprofit' && measure !== 'svloss' ? cohortRecipe(measure, 'lthsth', 'aggregated') : { unavailable: 'parts' };
  const all = cohort === 'aggregated', groups = all ? null : table[cohort];
  if (!all && !groups) return null;
  const names = part => (all ? [TOTAL[part] === undefined ? part : TOTAL[part]] : groups.map(g => `${prefix}${g}_${part}`));
  const S = part => { const n = names(part); return n.includes(null) ? null : { parts: n, fn: sum(n) }; };
  const one = (part, unit, how) => { const s = S(part); return s && { parts: s.parts, combine: s.fn, unit, how: how || (s.parts.length > 1 ? `sum of ${s.parts.join(' + ')}` : s.parts[0]) }; };
  const ratio = (a, b, unit, how, scale = 1) => { const x = S(a), y = S(b); return x && y && { parts: [...x.parts, ...y.parts], combine: div(x.fn, y.fn, scale), unit, how }; };
  switch (measure) {
    case 'supply': return one('supply', 'BTC');
    case 'mcap': return one('supply_usd', 'USD');
    case 'rcap': return one('realized_cap', 'USD');
    case 'rprice': return ratio('realized_cap', 'supply', 'USD', 'realized cap / supply');
    case 'rprofit': return one('realized_profit_sum_24h', 'USD');
    case 'rloss': return one('realized_loss_sum_24h', 'USD');
    case 'sv': return one('transfer_volume_sum_24h', 'BTC');
    case 'svprofit': return one('transfer_volume_in_profit_sum_24h', 'BTC');
    case 'svloss': return one('transfer_volume_in_loss_sum_24h', 'BTC');
    case 'mvrv': return ratio('supply_usd', 'realized_cap', 'ratio', 'market value / realized cap');
    case 'sopr': { const v = S('value_destroyed_sum_24h'), n = S('net_realized_pnl_sum_24h'); return v && n && { parts: [...v.parts, ...n.parts], combine: vals => { const a = v.fn(vals), b = n.fn(vals); return a === null || b === null || a === b ? null : a / (a - b); }, unit: 'ratio', how: 'value spent / (value spent - net realized P/L), each summed over the cohort' }; }
    default: return null;
  }
}

const D = (name, unit, how) => ({ parts: [name], combine: v => (Number.isFinite(v[name]) ? v[name] : null), unit, how: how || name });
const R = (a, b, unit, how, scale = 1) => ({ parts: [a, b], combine: v => (Number.isFinite(v[a]) && Number.isFinite(v[b]) && v[b] !== 0 ? v[a] / v[b] * scale : null), unit, how });
// Named Alpha Lab indicators with a public definition and verified parts.
const NAMED = {
  active_addr: D('active_address_count_avg_24h', 'addresses'), new_addr: D('new_address_count_sum_24h', 'addresses'), mvrv: D('mvrv', 'ratio'), mvrv_lth: D('lth_mvrv', 'ratio'), mvrv_sth: D('sth_mvrv', 'ratio'),
  nupl: D('nupl', 'ratio'), sth_nupl: D('sth_nupl', 'ratio'), lth_nupl: D('lth_nupl', 'ratio'), net_realized_pl: D('net_realized_pnl_sum_24h', 'USD'), realized_profit: D('realized_profit_sum_24h', 'USD'), realized_loss: D('realized_loss_sum_24h', 'USD'),
  sopr: D('sopr_24h', 'ratio'), asopr: D('adjusted_sopr_24h', 'ratio'), sth_sopr: D('sth_sopr_24h', 'ratio'), lth_sopr: D('lth_sopr_24h', 'ratio'), reserve_risk: D('reserve_risk', 'ratio'), cdd: D('coindays_destroyed_sum_24h', 'coin-days'),
  dormancy: D('dormancy_24h', 'days'), lth_supply: D('lth_supply', 'BTC'), sth_supply: D('sth_supply', 'BTC'), tx_count: D('tx_count_sum_24h', 'transactions'), utxo_count: D('utxo_count', 'UTXOs'), hashrate: D('hashrate', 'hash/s'),
  difficulty: D('difficulty', 'difficulty'), thermocap: D('thermo_cap', 'USD'), fees_total: D('fees_sum_24h', 'BTC'), liveliness: D('liveliness', 'ratio'), supply_profit: D('supply_in_profit_share', '%'),
  realized_cap: D('realized_cap', 'USD'), realized_price: D('realized_price', 'USD'), realized_price_median: D('median_realized_price', 'USD'),
  pl_ratio: R('realized_profit_sum_24h', 'realized_loss_sum_24h', 'ratio', 'realized profit / realized loss'),
  rel_unrealized_profit: R('unrealized_profit', 'market_cap', 'ratio', 'unrealized profit / market cap'),
  mvrv_median: R('price', 'median_realized_price', 'ratio', 'price / median realized price'),
  nvt: R('market_cap', 'transfer_volume_sum_24h_usd', 'ratio', 'market cap / daily transfer volume (USD)'),
  asol: R('coindays_destroyed_sum_24h', 'transfer_volume_sum_24h', 'days', 'coin-days destroyed / coins spent'),
  supply_1y: { parts: ['circulating_supply', ...['1y_to_18m', '18m_to_2y', '2y_to_3y', '3y_to_4y', '4y_to_5y', '5y_to_6y', '6y_to_7y', '7y_to_8y', '8y_to_10y', '10y_to_12y', '12y_to_15y', 'over_15y'].map(b => `age_${b}_supply`)], unit: '%', how: 'supply last moved over 1 year ago / circulating supply' },
  supply_2y: { parts: ['circulating_supply', ...['2y_to_3y', '3y_to_4y', '4y_to_5y', '5y_to_6y', '6y_to_7y', '7y_to_8y', '8y_to_10y', '10y_to_12y', '12y_to_15y', 'over_15y'].map(b => `age_${b}_supply`)], unit: '%', how: 'supply last moved over 2 years ago / circulating supply' },
};
for (const k of ['supply_1y', 'supply_2y']) { const [total, ...bands] = NAMED[k].parts; NAMED[k].combine = v => { const s = sum(bands)(v); return s === null || !v[total] ? null : s / v[total] * 100; }; }

/** Why an Alpha Lab metric has no recipe, for the ones known to be out of reach. */
export const UNAVAILABLE = Object.freeze({
  entity: 'needs entity clustering (exchanges, miners, entities), which Bitview does not publish',
  proprietary: 'a Glassnode formula that is not public, so it is not rebuilt',
  bands: "Alpha Lab's Fibonacci P/L band edges do not line up with Bitview's 10% steps",
  parts: 'Bitview does not publish the series this needs for that cohort',
});
const MISSING = /^(profit_addr|loss_addr|addr_profit_pct|utxo_profit|utxo_loss)$/;
// Rolling definitions, computed from each day's past only (no look-ahead). lookback is the extra history fetched.
const mean = a => a.reduce((s, x) => s + x, 0) / a.length;
const WINDOWED = {
  stf: { parts: ['circulating_supply', 'subsidy_sum_1y'], lookback: 0, unit: 'ratio', how: 'circulating supply / coins issued over the last year', at: (c, i) => (c.subsidy_sum_1y[i] ? c.circulating_supply[i] / c.subsidy_sum_1y[i] : null) },
  puell: { parts: ['subsidy_sum_24h_usd'], lookback: 365, unit: 'ratio', how: 'daily issuance in USD / its 365-day average', at: (c, i) => { if (i < 364) return null; const w = c.subsidy_sum_24h_usd.slice(i - 364, i + 1); return w.some(v => !Number.isFinite(v)) ? null : c.subsidy_sum_24h_usd[i] / mean(w); } },
  nvts: { parts: ['market_cap', 'transfer_volume_sum_24h_usd'], lookback: 90, unit: 'ratio', how: 'market cap / 90-day average daily transfer volume (USD)', at: (c, i) => { if (i < 89) return null; const w = c.transfer_volume_sum_24h_usd.slice(i - 89, i + 1); return w.some(v => !Number.isFinite(v)) ? null : c.market_cap[i] / mean(w); } },
  mvrv_z: { parts: ['market_cap', 'realized_cap'], lookback: 'all', unit: 'z', how: '(market cap - realized cap) / standard deviation of market cap from the start of the series to that day', at: (c, i, st) => { const x = c.market_cap[i]; if (!Number.isFinite(x) || !Number.isFinite(c.realized_cap[i])) return null; st.n++; const d = x - st.mean; st.mean += d / st.n; st.m2 += d * (x - st.mean); return st.n < 30 ? null : (x - c.realized_cap[i]) / Math.sqrt(st.m2 / st.n); } },
};
const ENTITY = /^(send_ex|recv_ex|ex_balance|ex_netchange|miner_change|miner_balance|illiquid|liquid|accum_balance|entities_profit_pct|acc_trend)/;
const PROPRIETARY = /^(proximity_|seller_exhaustion|fear_greed|rhodl|binary_cdd|cvdd|dormancy_flow|ssr|acc_trend_score)/;

/** The recipe for an Alpha Lab metric id, or { unavailable: reason }. */
export function alphalabRecipe(id) {
  const key = String(id || '').trim();
  if (NAMED[key]) return { id: key, ...NAMED[key] };
  let m = /^(hodlw|rchodlw)_(.+)$/.exec(key);
  if (m) {
    const share = m[1] === 'hodlw' ? cohortRecipe('supply', 'age', m[2]) : cohortRecipe('rcap', 'age', m[2]);
    const total = m[1] === 'hodlw' ? 'circulating_supply' : 'realized_cap';
    return share ? { id: key, parts: [...share.parts, total], combine: v => { const s = share.combine(v); return s === null || !v[total] ? null : s / v[total] * 100; }, unit: '%', how: `${m[1] === 'hodlw' ? 'supply' : 'realized cap'} of the band / ${total}` } : { id: key, unavailable: 'bands' };
  }
  m = /^(mvrv|sopr)ws_(.+)$/.exec(key);
  if (m) { const r = cohortRecipe(m[1], 'ws', m[2]); return r ? { id: key, ...r } : { id: key, unavailable: 'bands' }; }
  m = /^brk_([a-z]+)_(age|ws|pnl|pnlrel|lthsth)_(.+?)(?:_pct)?$/.exec(key);
  if (m) {
    const [, measure, dim, rawCohort] = m, cohort = dim === 'pnl' || dim === 'pnlrel' ? `${rawCohort}_pct`.replace('aggregated_pct', 'aggregated') : rawCohort;
    if (dim === 'pnlrel') { const r = cohortRecipe('supply', 'pnl', cohort); return r ? { id: key, parts: [...r.parts, 'circulating_supply'], combine: v => { const s = r.combine(v); return s === null || !v.circulating_supply ? null : s / v.circulating_supply * 100; }, unit: '%', how: 'supply in the P/L band / circulating supply' } : { id: key, unavailable: 'bands' }; }
    const r = cohortRecipe(measure, dim, cohort);
    return r ? { id: key, ...r } : { id: key, unavailable: 'bands' };
  }
  if (WINDOWED[key]) return { id: key, ...WINDOWED[key] };
  if (MISSING.test(key)) return { id: key, unavailable: 'parts' };
  if (ENTITY.test(key)) return { id: key, unavailable: 'entity' };
  if (PROPRIETARY.test(key)) return { id: key, unavailable: 'proprietary' };
  return null;
}

export function createBitview({ fetchImpl = fetch, base = BASE, now = () => Date.now() } = {}) {
  async function get(url) {
    const response = await fetchImpl(url, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(30000) });
    const body = await response.json().catch(() => null);
    if (!response.ok) throw new Error(`Bitview: ${String(body?.error?.message || `HTTP ${response.status}`).slice(0, 200)}`);
    return body;
  }
  /** Daily values for several series over the last `days` days, dated by Bitview's own date series. */
  async function daily(names, days = 365) {
    // Bitview refuses a request above a weight of 320,000. Measured on 2026-11-19: a series costs 16 a day and the
    // dates 4 a day (11 series over 4,100 days weighed 672,400), so a long read asks for fewer series at a time.
    const want = ['date', ...new Set(names)], out = {}, span = Math.max(1, Math.floor(days)), per = Math.max(1, Math.min(20, Math.floor((300000 / span - 4) / 16)));
    for (let i = 0; i < want.length; i += per) {
      const chunk = want.slice(i, i + per), body = await get(`${base}/bulk?series=${chunk.map(encodeURIComponent).join(',')}&index=day1&start=-${span}`);
      if (!Array.isArray(body)) throw new Error('Bitview returned an unexpected bulk shape');
      chunk.forEach((name, j) => { out[name] = body[j]?.data || []; });
    }
    // The newest row is the day still running (its flows are partial), so only complete UTC days are returned.
    const today = new Date(now()).toISOString().slice(0, 10), dates = out.date;
    return dates.map((date, i) => ({ date, values: Object.fromEntries(names.map(n => [n, out[n][i] ?? null])) })).filter(r => r.date < today);
  }
  /** One Alpha Lab metric rebuilt from Bitview, or a refusal that names why it is out of reach. */
  async function metric({ id, days = 365 } = {}) {
    const recipe = alphalabRecipe(id);
    if (!recipe) throw new Error(`No Bitview recipe for "${id}"; search the Alpha Lab names first`);
    if (recipe.unavailable) throw new Error(`${id} is not available from Bitview: ${UNAVAILABLE[recipe.unavailable]}`);
    const span = Math.min(Math.max(2, Math.floor(Number(days) || 365)), 7000);
    let rows;
    if (recipe.at) {
      const got = await daily(recipe.parts, recipe.lookback === 'all' ? 7000 : span + recipe.lookback + 1), cols = Object.fromEntries(recipe.parts.map(p => [p, got.map(r => r.values[p])])), state = { n: 0, mean: 0, m2: 0 };
      rows = got.map((r, i) => ({ date: r.date, value: recipe.at(cols, i, state) })).slice(-span);
    } else rows = (await daily(recipe.parts, span + 1)).map(r => ({ date: r.date, value: recipe.combine(r.values) }));
    rows = rows.filter(r => r.value !== null && Number.isFinite(r.value));
    return { kind: 'onchain_metric', source: 'Bitview (Bitcoin Research Kit)', id: recipe.id, unit: recipe.unit, how: recipe.how, parts: recipe.parts, observed_at: Math.floor(now() / 1000), rows,
      note: 'Rebuilt from Bitview series as stated in how; daily, dated by Bitview. Not Glassnode data: definitions match the named Alpha Lab metric, sources differ.' };
  }
  return { get, daily, metric, search: q => get(`${base}/search?q=${encodeURIComponent(q)}&limit=20`) };
}
