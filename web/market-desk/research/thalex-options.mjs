import { referenceCheck } from './reference-check.mjs';
import { optionsHistoryAnalysisTools } from './options-history-analysis.mjs';
// Thalex options analytics for the research chat (2026-11-09, phase 1 of the thalextech.github.io visuals): an
// option position's payoff, one expiry's chain with its smile, volatility skew and term structure, the futures basis
// curve and perpetual funding carry. Reimplemented from the textbook math, not from thalextech's (unlicensed) code.
// Every figure comes from Thalex's public data: marks, IVs and forwards from one live-feed snapshot, futures and the
// perpetual from /ticker, history from the mark and index history endpoints. Prices are Black-76 on each expiry's
// forward with zero rates (sources/thalex/thalex.mjs).
import { underlyingOf, black, probAbove, YEAR_SECONDS } from '../../research/sources/thalex/thalex.mjs';
import { SHAPE_BUDGET } from '../../research/core/output-shape.mjs';

const object = (properties, required = []) => ({ type: 'object', properties, required, additionalProperties: false });
const UNDERLYING = { type: 'string', enum: ['BTC', 'ETH'], description: 'BTC or ETH (default BTC)' };
const EXPIRY = { type: 'string', pattern: '^(\\d{4}-\\d{2}-\\d{2}|month_end)$', description: 'A listed expiry date (YYYY-MM-DD), or month_end for "end of month": this month\'s last listed expiry, or the next month\'s once it has passed' };
const DAYS = { type: 'number', minimum: 0, maximum: 400, description: 'Target days to expiry; the nearest listed expiry is used' };
const SOURCES = { thalex: 'Thalex public market data', deribit: 'Deribit public market data' }, VENUE = { thalex: 'Thalex', deribit: 'Deribit' };
const EXCHANGE = { type: 'string', enum: ['deribit', 'thalex'], description: 'deribit (default, the deepest market) or thalex' };
const coin = u => u.replace(/USD$/, '');
const round = (v, d = 6) => (Number.isFinite(v) ? +v.toFixed(d) : null);
const pct = v => (Number.isFinite(v) ? +(v * 100).toFixed(2) : null);
// Every tool result names its card so the model cites it instead of redrawing it (chat test, 2026-11-09).
const shown = what => ({ already_displayed: what, note: 'The card is on screen; cite its figures (the *_pct fields are percent) instead of drawing it again.' });
const median = a => { const s = a.filter(Number.isFinite).sort((x, y) => x - y); return s.length ? s[Math.floor(s.length / 2)] : null; };

/** The listed options of one underlying, grouped by expiry, with each expiry's forward from the snapshot. */
export function optionChain(instrumentsList, snapshot, underlying, nowSec) {
  const byExpiry = new Map();
  for (const i of instrumentsList || []) {
    if (i.type !== 'option' || i.underlying !== underlying || !(i.expiration_timestamp > nowSec)) continue;
    const q = snapshot[i.instrument_name];
    if (!q || !(q.iv > 0) || !Number.isFinite(q.mark)) continue;
    const e = byExpiry.get(i.expiry_date) || { expiry: i.expiry_date, expiration: i.expiration_timestamp, T: (i.expiration_timestamp - nowSec) / YEAR_SECONDS, options: [] };
    e.options.push({ name: i.instrument_name, type: i.option_type, strike: i.strike_price, mark: q.mark, iv: q.iv, forward: q.forward, index: q.index, bid: q.bid, ask: q.ask });
    byExpiry.set(i.expiry_date, e);
  }
  const out = [...byExpiry.values()].sort((a, b) => a.expiration - b.expiration);
  for (const e of out) { e.forward = median(e.options.map(o => o.forward)); e.index = median(e.options.map(o => o.index)); e.options.sort((a, b) => a.strike - b.strike || (a.type < b.type ? -1 : 1)); }
  return out;
}

export function pickExpiry(chain, { expiry, days } = {}, minDays = 7) {
  if (!chain.length) throw new Error('No listed options with live marks');
  // "End of month" is the first month still listed, at its last expiry (2026-11-11: days 30 read as December).
  if (expiry === 'month_end') { const first = chain.map(e => e.expiry).sort()[0].slice(0, 7); expiry = chain.map(e => e.expiry).filter(x => x.startsWith(first)).sort().at(-1); }
  if (expiry) { const hit = chain.find(e => e.expiry === expiry); if (!hit) { const t = Date.parse(expiry), near = Number.isFinite(t) ? [...chain].sort((a, b) => Math.abs(Date.parse(a.expiry) - t) - Math.abs(Date.parse(b.expiry) - t))[0]?.expiry : null; throw new Error(`No listed expiry ${expiry}${near ? `; the nearest listed is ${near}: price that one and say it replaces ${expiry}` : ''}; listed: ${chain.map(e => e.expiry).join(', ')}`); } return hit; }
  const target = Number.isFinite(days) ? days : minDays;
  return chain.reduce((best, e) => (Math.abs(e.T * 365.25 - target) < Math.abs(best.T * 365.25 - target) ? e : best));
}

/** At-the-money IV of one expiry: out-of-the-money IVs interpolated linearly in log-moneyness at the forward. */
export function atmIv(e) {
  const otm = e.options.filter(o => (o.type === 'call' ? o.strike >= e.forward : o.strike <= e.forward)).map(o => ({ k: Math.log(o.strike / e.forward), iv: o.iv })).sort((a, b) => a.k - b.k);
  const below = otm.filter(p => p.k <= 0).at(-1), above = otm.find(p => p.k >= 0);
  if (below && above) return below.k === above.k ? below.iv : below.iv + (above.iv - below.iv) * (0 - below.k) / (above.k - below.k);
  return (below || above)?.iv ?? null;
}

/** IV at a target absolute delta on one wing (calls above the forward, puts below), interpolated in delta. */
export function ivAtDelta(e, type, target) {
  const pts = e.options.filter(o => o.type === type && (type === 'call' ? o.strike >= e.forward : o.strike <= e.forward))
    .map(o => ({ d: Math.abs(black(type, e.forward, o.strike, e.T, o.iv).delta), iv: o.iv })).sort((a, b) => a.d - b.d);
  const lo = pts.filter(p => p.d <= target).at(-1), hi = pts.find(p => p.d >= target);
  if (!lo || !hi) return null;
  return lo.d === hi.d ? lo.iv : lo.iv + (hi.iv - lo.iv) * (target - lo.d) / (hi.d - lo.d);
}

/** Constant-tenor volatility: total variance interpolated linearly in time between the bracketing expiries. */
export function atTenor(points, days) {
  const T = days / 365.25, ok = points.filter(p => Number.isFinite(p.iv) && p.T > 0).sort((a, b) => a.T - b.T);
  const lo = ok.filter(p => p.T <= T).at(-1), hi = ok.find(p => p.T >= T);
  if (!lo || !hi) return null;
  if (lo.T === hi.T) return lo.iv;
  const w = lo.iv ** 2 * lo.T + (hi.iv ** 2 * hi.T - lo.iv ** 2 * lo.T) * (T - lo.T) / (hi.T - lo.T);
  return w > 0 ? Math.sqrt(w / T) : null;
}

/** Annualized close-to-close volatility of hourly index closes over the last `days`. */
export function realizedVol(rows, days) {
  const closes = rows.slice(-Math.round(days * 24) - 1).map(r => r[4]).filter(v => v > 0);
  if (closes.length < 24) return null;
  let s = 0; for (let i = 1; i < closes.length; i++) s += Math.log(closes[i] / closes[i - 1]) ** 2;
  return Math.sqrt(s / (closes.length - 1) * 24 * 365.25);
}

/** The same estimator as a rolling series: one value per hourly close, in vol points, at timestamps in milliseconds. */
export function rollingRealizedVol(rows, days) {
  const n = Math.round(days * 24), out = [];
  for (let end = n; end < rows.length; end++) { const v = realizedVol(rows.slice(end - n, end + 1), days); if (v != null) out.push([rows[end][0] * 1000, v * 100]); }
  return out;
}

function resolveLeg(chain, leg) {
  const e = pickExpiry(chain, { expiry: leg.expiry, days: leg.days }, 30);
  const sameType = e.options.filter(o => o.type === leg.type);
  if (!sameType.length) throw new Error(`No ${leg.type}s listed for ${e.expiry}`);
  const want = leg.strike === undefined || leg.strike === 'atm' ? e.forward : Number(leg.strike);
  const o = sameType.reduce((best, x) => (Math.abs(x.strike - want) < Math.abs(best.strike - want) ? x : best));
  const qty = Number.isFinite(leg.quantity) && leg.quantity > 0 ? leg.quantity : 1, sign = leg.side === 'short' ? -1 : 1;
  return { ...o, expiry: e.expiry, T: e.T, forward: e.forward, qty, sign, side: sign > 0 ? 'long' : 'short', ...(Number.isFinite(leg.strike) && leg.strike !== o.strike ? { requested_strike: leg.strike } : {}) };
}

/** P&L in USD of a set of resolved legs at underlying price S, `elapsed` years from now (0 = now). */
function pnlAt(legs, S, elapsed, spot) {
  let total = 0;
  for (const l of legs) {
    // The forward's premium over spot shrinks with the time left, so at a leg's expiry its forward is the price itself.
    const tau = l.T - elapsed, F = S * (l.forward / spot) ** (Math.max(tau, 0) / l.T);
    total += l.sign * l.qty * (black(l.type, F, l.strike, Math.max(tau, 0), l.iv).value - l.mark);
  }
  return total;
}

// Same-expiry intrinsic P&L is piecewise linear for nonnegative underlying prices.
// Its finite extrema occur at zero or a strike; only the right tail can be unbounded.
function contractualLimits(legs) {
  const prices = [...new Set([0, ...legs.map(l => l.strike)])].sort((a, b) => a - b);
  const pnl = S => legs.reduce((sum, l) => sum + l.sign * l.qty * ((l.type === 'call' ? Math.max(S - l.strike, 0) : Math.max(l.strike - S, 0)) - l.mark), 0);
  const points = prices.map(S => [S, pnl(S)]), values = points.map(p => p[1]);
  const slope = legs.filter(l => l.type === 'call').reduce((sum, l) => sum + l.sign * l.qty, 0), roots = [];
  for (let i = 0; i < points.length; i++) {
    const [x, y] = points[i];
    if (y === 0) roots.push(x);
    if (i && points[i - 1][1] * y < 0) {
      const [previousX, previousY] = points[i - 1];
      roots.push(previousX - previousY * (x - previousX) / (y - previousY));
    }
  }
  const [lastX, lastY] = points.at(-1), tailRoot = slope ? lastX - lastY / slope : null;
  if (tailRoot > lastX) roots.push(tailRoot);
  return { risk_limits_basis: 'contractual_at_expiry', max_profit: slope > 0 ? null : round(Math.max(...values), 2),
    max_loss: slope < 0 ? null : round(Math.min(...values), 2), profit_unbounded: slope > 0, loss_unbounded: slope < 0,
    breakevens: [...new Set(roots.map(value => round(value, 2)))].sort((a, b) => a - b) };
}

export function payoffAnalysis(legs, spot) {
  const first = Math.min(...legs.map(l => l.T)), ivRef = legs.reduce((a, l) => a + l.iv, 0) / legs.length, sd = ivRef * Math.sqrt(first);
  const lo = spot * Math.exp(-3 * sd), hi = spot * Math.exp(3 * sd), n = 81, grid = Array.from({ length: n }, (_, i) => lo + (hi - lo) * i / (n - 1));
  const strikes = legs.map(l => l.strike).filter(k => k > lo && k < hi), xs = [...new Set([...grid, ...strikes, spot])].sort((a, b) => a - b);
  const curve = elapsed => xs.map(S => [round(S, 2), round(pnlAt(legs, S, elapsed, spot), 2)]);
  const atExpiry = curve(first), now = curve(0), half = curve(first / 2);
  const breakevens = [];
  for (let i = 1; i < atExpiry.length; i++) { const [x0, y0] = atExpiry[i - 1], [x1, y1] = atExpiry[i]; if (y0 === 0) breakevens.push(x0); else if (y0 * y1 < 0) breakevens.push(round(x0 + (x1 - x0) * (-y0) / (y1 - y0), 2)); }
  const ys = atExpiry.map(p => p[1]), maxP = Math.max(...ys), minP = Math.min(...ys);
  // Probability of profit at the first expiry: lognormal mass over the price ranges where the expiry P&L is positive.
  const Fref = legs.find(l => l.T === first).forward;
  let pop = 0;
  for (let i = 1; i < atExpiry.length; i++) { const [x0, y0] = atExpiry[i - 1], [x1, y1] = atExpiry[i]; if ((y0 + y1) / 2 > 0) pop += probAbove(Fref, x0, first, ivRef) - probAbove(Fref, x1, first, ivRef); }
  if (ys[0] > 0) pop += 1 - probAbove(Fref, xs[0], first, ivRef);
  if (ys.at(-1) > 0) pop += probAbove(Fref, xs.at(-1), first, ivRef);
  const greeks = { delta: 0, gamma: 0, theta: 0, vega: 0 };
  for (const l of legs) { const g = black(l.type, l.forward, l.strike, l.T, l.iv); for (const k of Object.keys(greeks)) greeks[k] += l.sign * l.qty * g[k]; }
  return { curves: { at_expiry: atExpiry, now, halfway: half }, breakevens, max_profit: round(maxP, 2), max_loss: round(minP, 2),
    profit_unbounded: ys.at(-1) === maxP && ys.at(-1) > ys.at(-2) || ys[0] === maxP && ys[0] > ys[1], loss_unbounded: ys.at(-1) === minP && ys.at(-1) < ys.at(-2) || ys[0] === minP && ys[0] < ys[1],
    probability_of_profit: round(Math.min(1, Math.max(0, pop)), 4), range: [round(lo, 2), round(hi, 2)], greeks: Object.fromEntries(Object.entries(greeks).map(([k, v]) => [k, round(v, 6)])),
    ...(legs.every(l => l.T === first) ? contractualLimits(legs) : { risk_limits_basis: 'sampled_first_expiry' }) };
}

/** Max pain: the settlement price, among listed strikes, at which the expiry's options pay their holders the least. */
export function maxPain(options) {
  const strikes = [...new Set(options.map(o => o.strike))].sort((a, b) => a - b);
  let best = null;
  for (const S of strikes) {
    let pay = 0;
    for (const o of options) { const oi = o.open_interest || 0; if (oi) pay += oi * (o.type === 'call' ? Math.max(S - o.strike, 0) : Math.max(o.strike - S, 0)); }
    if (!best || pay < best.payout) best = { strike: S, payout: pay };
  }
  return best;
}
// Deribit combo codes on block legs, named as traders read them.
const COMBOS = { PS: 'put spread', CS: 'call spread', PSR12: 'put ratio 1x2', CSR12: 'call ratio 1x2', PSR13: 'put ratio 1x3', CSR13: 'call ratio 1x3', PBUT: 'put butterfly', CBUT: 'call butterfly', STRD: 'straddle', STRG: 'strangle', RR: 'risk reversal', CCAL: 'call calendar', PCAL: 'put calendar', CDIAG: 'call diagonal', PDIAG: 'put diagonal', IC: 'iron condor', IB: 'iron butterfly', CCOND: 'call condor', PCOND: 'put condor', CLAD: 'call ladder', PLAD: 'put ladder' };
export const comboName = id => { const code = String(id || '').split('-')[1]; return code ? (COMBOS[code] || code) : null; };
const parseInstrument = name => { const m = /^[A-Z]+-(\d{1,2}[A-Z]{3}\d{2})-(\d+(?:d\d+)?)-([CP])$/.exec(name || ''); return m ? { expiry_code: m[1], strike: Number(m[2].replace('d', '.')), type: m[3] === 'C' ? 'call' : 'put' } : {}; };

export function thalexTools(thalex, { now = () => Date.now(), deribit = null, historyAnalysis = null } = {}) {
  const nowSec = () => now() / 1000;
  async function chainOf(underlying, wanted = []) {
    const [list, snap] = await Promise.all([thalex.instruments(), thalex.optionsSnapshot(underlying)]);
    // A strike asked for by number that the feed did not carry is read once from its ticker.
    for (const name of wanted) if (!snap[name] && list.some(i => i.instrument_name === name)) { const q = await thalex.ticker(name).catch(() => null); if (q && q.iv > 0) snap[name] = { at: q.mark_timestamp, mark: q.mark_price, index: q.index, forward: q.forward, iv: q.iv, bid: q.best_bid_price ?? null, ask: q.best_ask_price ?? null }; }
    const chain = optionChain(list, snap, underlying, nowSec());
    if (!chain.length) throw new Error(`Thalex returned no live ${coin(underlying)} option marks`);
    return chain;
  }
  async function deribitChain(underlying) {
    if (!deribit) throw new Error('Deribit is not configured for the desk');
    const t = nowSec(), byExpiry = new Map();
    for (const o of await deribit.options(coin(underlying))) {
      if (!(o.expiration > t) || !(o.iv > 0) || !Number.isFinite(o.mark)) continue;
      const e = byExpiry.get(o.expiry_date) || { expiry: o.expiry_date, expiration: o.expiration, T: (o.expiration - t) / YEAR_SECONDS, options: [] };
      e.options.push(o); byExpiry.set(o.expiry_date, e);
    }
    const out = [...byExpiry.values()].sort((a, b) => a.expiration - b.expiration);
    for (const e of out) { e.forward = median(e.options.map(o => o.forward)); e.index = median(e.options.map(o => o.index)); e.options.sort((a, b) => a.strike - b.strike || (a.type < b.type ? -1 : 1)); }
    if (!out.length) throw new Error(`Deribit returned no live ${coin(underlying)} option marks`);
    return out;
  }
  // Deribit is the default venue when the desk has its reader; without one, the options views read Thalex.
  const venueOf = exchange => (exchange === 'thalex' || (!exchange && !deribit) ? 'thalex' : 'deribit');
  const chainFor = (exchange, ul, wanted) => (venueOf(exchange) === 'thalex' ? chainOf(ul, wanted) : deribitChain(ul));
  const head = (kind, underlying, extra, exchange = 'thalex') => ({ kind, source: SOURCES[venueOf(exchange)], exchange: venueOf(exchange), underlying: coin(underlying), observed_at: Math.floor(nowSec()), ...extra });

  const payoff = async ({ underlying = 'BTC', legs = [], strategy, quantity = 1, side = 'long', strike = 'atm', width_pct = 5, expiry, days, exchange } = {}) => {
    const ul = underlyingOf(underlying), venue = venueOf(exchange);
    if (!Array.isArray(legs) || legs.length > 6) throw new Error('legs: at most six option legs');
    if (!legs.length) {
      if (!Number.isFinite(quantity) || quantity < 0.01 || quantity > 1000) throw new Error('quantity must be between 0.01 and 1000');
      if (!strategy) throw new Error('Provide legs, or a strategy (straddle, strangle, call or put) with strike "atm" and days/expiry.');
      if (!['straddle', 'strangle', 'call', 'put'].includes(strategy)) throw new Error('strategy: straddle, strangle, call or put');
      const chain = await chainFor(venue, ul, []), e = pickExpiry(chain, { expiry, days }, 30), atm = e.forward, k = strike === 'atm' || strike == null ? atm : Number(strike);
      if (!Number.isFinite(k) || k <= 0) throw new Error('strike must be a positive number or "atm"');
      const leg = (type, at) => ({ type, side, strike: round(at, 2), expiry: e.expiry, quantity });
      if (strategy === 'straddle') legs = [leg('call', k), leg('put', k)];
      else if (strategy === 'strangle') legs = [leg('call', atm * (1 + width_pct / 100)), leg('put', atm * (1 - width_pct / 100))];
      else legs = [leg(strategy, k)];
    }
    const list = venue === 'thalex' ? await thalex.instruments() : [];
    const wanted = legs.filter(l => Number.isFinite(l.strike) && l.expiry).map(l => list.find(i => i.underlying === ul && i.type === 'option' && i.expiry_date === l.expiry && i.strike_price === l.strike && i.option_type === l.type)?.instrument_name).filter(Boolean);
    const chain = await chainFor(venue, ul, wanted), resolved = legs.map(l => resolveLeg(chain, l)), spot = chain[0].index;
    const a = payoffAnalysis(resolved, spot), net = resolved.reduce((s, l) => s + l.sign * l.qty * l.mark, 0);
    return head('options_payoff', ul, { index: round(spot, 2), expiries: chain.map(x => x.expiry), quote_kind: 'mark', units: { premium: 'USD', pnl: 'USD', strike: 'USD', quantity: coin(ul) }, first_expiry: resolved.reduce((a2, l) => (l.T < a2.T ? l : a2)).expiry,
      // Bid, ask and open interest where the venue reports them (2026-11-11): the mark alone cannot say whether a
      // position is executable or how deep it is. Null is a missing reading, never zero.
      legs: resolved.map(l => ({ instrument: l.name, type: l.type, strike: l.strike, ...(l.requested_strike ? { requested_strike: l.requested_strike } : {}), expiry: l.expiry, side: l.side, quantity: l.qty, mark: round(l.mark, 2), bid: round(l.bid, 2), ask: round(l.ask, 2), open_interest: l.open_interest ?? null, volume: l.volume ?? null, iv: round(l.iv, 4), iv_pct: pct(l.iv), delta: round(black(l.type, l.forward, l.strike, l.T, l.iv).delta, 4) })),
      net_premium: round(net, 2), net_label: net >= 0 ? 'debit' : 'credit', ...a, probability_of_profit_pct: pct(a.probability_of_profit), presentation_hints: shown('options payoff card: P&L curves, break-evens, limits, greeks and legs'),
      note: `P&L in USD per the quantities shown, from ${VENUE[venue]} marks; curves price each leg with Black-76 at its own IV held fixed, so they show time decay, not a volatility change. The chart covers three standard deviations to the first expiry. ${a.risk_limits_basis === 'contractual_at_expiry' ? 'Risk limits and break-evens use contractual intrinsic payoffs over all nonnegative underlying prices, independently of the chart range.' : 'Mixed-expiry limits and break-evens are sampled first-expiry estimates within the chart range, not contractual bounds.'} Marks are not an executable quote; fees and slippage are excluded. Probability of profit is lognormal at the average leg IV, not a forecast.` }, venue);
  };

  const chainTool = async ({ underlying = 'BTC', expiry, days, exchange } = {}) => {
    const ul = underlyingOf(underlying), venue = venueOf(exchange), chain = await chainFor(venue, ul), e = pickExpiry(chain, { expiry, days });
    const strikes = [...new Set(e.options.map(o => o.strike))].sort((a, b) => a - b);
    const side = (o) => { if (!o) return null; const g = black(o.type, e.forward, o.strike, e.T, o.iv); return { mark: round(o.mark, 2), iv: round(o.iv, 4), iv_pct: pct(o.iv), delta: round(g.delta, 4), gamma: round(g.gamma, 8), theta: round(g.theta, 2), vega: round(g.vega, 2), bid: o.bid, ask: o.ask }; };
    const rows = strikes.map(k => ({ strike: k, call: side(e.options.find(o => o.strike === k && o.type === 'call')), put: side(e.options.find(o => o.strike === k && o.type === 'put')) }));
    // Each month's last listed expiry is the monthly one (2026-11-11: "end of month" read Nov 27 as "not the end of
    // November", though it is November's last listed expiry).
    const ends = {}; for (const x of chain) { const m = x.expiry.slice(0, 7); if (!ends[m] || x.expiry > ends[m]) ends[m] = x.expiry; }
    return head('option_chain', ul, { expiry: e.expiry, month_end_expiry: ends[e.expiry.slice(0, 7)], is_month_end: ends[e.expiry.slice(0, 7)] === e.expiry, month_end_expiries: ends, days: round(e.T * 365.25, 2), forward: round(e.forward, 2), index: round(e.index, 2), atm_iv: round(atmIv(e), 4), atm_iv_pct: pct(atmIv(e)), expiries: chain.map(x => x.expiry), rows, presentation_hints: shown('options chain card with the volatility smile'),
      note: `Marks and IVs from ${VENUE[venue]}; greeks are Black-76 on the expiry forward at each option's own IV: delta per one unit, gamma per USD, theta in USD per day, vega in USD per volatility point.` }, venue);
  };

  const skew = async ({ underlying = 'BTC', delta = 25, exchange } = {}) => {
    const ul = underlyingOf(underlying), venue = venueOf(exchange), chain = await chainFor(venue, ul), d = Math.min(45, Math.max(5, Number(delta) || 25)) / 100;
    const per = chain.map(e => ({ expiry: e.expiry, T: e.T, days: round(e.T * 365.25, 2), atm: atmIv(e), call: ivAtDelta(e, 'call', d), put: ivAtDelta(e, 'put', d) }));
    const tenors = [7, 14, 30, 60, 90, 180].map(days => {
      const call = atTenor(per.map(p => ({ T: p.T, iv: p.call })), days), put = atTenor(per.map(p => ({ T: p.T, iv: p.put })), days), atm = atTenor(per.map(p => ({ T: p.T, iv: p.atm })), days);
      const rr = call !== null && put !== null ? call - put : null, fly = rr !== null && atm !== null ? (call + put) / 2 - atm : null;
      return { tenor_days: days, call_iv: round(call, 4), put_iv: round(put, 4), atm_iv: round(atm, 4), risk_reversal: round(rr, 4), butterfly: round(fly, 4), call_iv_pct: pct(call), put_iv_pct: pct(put), atm_iv_pct: pct(atm), risk_reversal_pts: pct(rr), butterfly_pts: pct(fly) };
    });
    return head('vol_skew', ul, { delta: Math.round(d * 100), index: round(chain[0].index, 2), tenors, presentation_hints: shown('volatility skew card: risk reversal and butterfly by tenor'), expiries: per.map(p => ({ expiry: p.expiry, days: p.days, atm_iv: round(p.atm, 4), call_iv: round(p.call, 4), put_iv: round(p.put, 4), risk_reversal: p.call !== null && p.put !== null ? round(p.call - p.put, 4) : null })),
      note: `Risk reversal is the ${Math.round(d * 100)}-delta call IV minus the put IV, in volatility points: negative means puts are dearer. Each expiry's wing IV is interpolated in delta; fixed tenors interpolate total variance between the listed expiries and are left empty outside them.` }, venue);
  };

  const term = async ({ underlying = 'BTC', exchange } = {}) => {
    const ul = underlyingOf(underlying), venue = venueOf(exchange), chain = await chainFor(venue, ul), t = Math.floor(nowSec());
    const points = chain.map(e => ({ expiry: e.expiry, T: e.T, days: round(e.T * 365.25, 2), atm_iv: atmIv(e), forward: e.forward }));
    const rows = points.map((p, i) => { const prev = points[i - 1]; const fw = prev && p.atm_iv && prev.atm_iv ? (p.atm_iv ** 2 * p.T - prev.atm_iv ** 2 * prev.T) / (p.T - prev.T) : null; const fv = fw !== null && fw > 0 ? Math.sqrt(fw) : null; return { expiry: p.expiry, days: p.days, atm_iv: round(p.atm_iv, 4), forward_vol: round(fv, 4), atm_iv_pct: pct(p.atm_iv), forward_vol_pct: pct(fv), forward: round(p.forward, 2) }; });
    let rv7 = null, rv30 = null, check = null;
    try {
      const hist = await thalex.indexHistory(ul, '1h', t - 31 * 86400, t); const r = hist?.index || []; rv7 = realizedVol(r, 7); rv30 = realizedVol(r, 30);
      // Reference check (reference-check.mjs): the same estimator over 15 days, hour by hour, against Deribit's own
      // historical volatility (a 15-day window on 365 days, measured 2026-11-12). It checks the index data and the math.
      if (deribit) { const hv = await deribit.get('get_historical_volatility', { currency: coin(ul) }); check = referenceCheck({ series: 'realized_vol', ours: rollingRealizedVol(r, 15), reference: Array.isArray(hv) ? hv : [], referenceSource: 'Deribit historical volatility (15-day window, hourly)' }); }
    } catch (e) { check ??= { series: 'realized_vol', status: 'not_checked', reason: String(e.message).slice(0, 160) }; }
    return head('vol_term_structure', ul, { index: round(chain[0].index, 2), rows, realized_vol_7d: round(rv7, 4), realized_vol_30d: round(rv30, 4), realized_vol_7d_pct: pct(rv7), realized_vol_30d_pct: pct(rv30), realized_vol_source: `Thalex ${coin(ul)}USD index, hourly closes`, ...(check ? { realized_vol_reference_check: check, ...(check.status === 'fail' ? { realized_vol_verified: false } : {}) } : {}), presentation_hints: shown('volatility term structure card with forward vol and realized vol'),
      note: 'ATM IV per listed expiry, interpolated at the forward. Forward vol is the volatility implied between consecutive expiries from total variance; an empty value means total variance fell, which a calendar arbitrage would exploit. Realized vol is close-to-close on hourly index closes (Thalex index).' }, venue);
  };

  // Compose existing analyses without treating their independent market reads as a single atomic snapshot.
  const volatilityExplorer = async ({ underlying = 'BTC', exchange, expiry, delta = 25, include_iv_history = true, history_days = 7, history_window_hours = 12 } = {}) => {
    const ul=underlyingOf(underlying);
    if(exchange!==undefined&&!['thalex','deribit'].includes(exchange))throw Error('exchange must be deribit or thalex');
    if(!Number.isFinite(delta)||delta<5||delta>45)throw Error('delta must be between 5 and 45');
    if(typeof include_iv_history!=='boolean')throw Error('include_iv_history must be true or false');
    if(!Number.isInteger(history_days)||history_days<1||history_days>30||!Number.isInteger(history_window_hours)||history_window_hours<2||history_window_hours>288)throw Error('Choose 1–30 history days and a 2–288 hour rolling window.');
    const venue=venueOf(exchange), names=['chain','skew','term'];
    const settled=await Promise.allSettled([
      chainTool({underlying:coin(ul),exchange:venue,expiry}),
      skew({underlying:coin(ul),exchange:venue,delta}),
      term({underlying:coin(ul),exchange:venue}),
    ]);
    const components={},errors=[];
    for(const [i,item] of settled.entries()){
      components[names[i]]=item.status==='fulfilled'?item.value:null;
      if(item.status==='rejected')errors.push({component:names[i],message:String(item.reason?.message||item.reason||'Data unavailable').slice(0,160)});
    }
    if(errors.length===names.length)throw Error(`No volatility components available: ${errors.map(e=>`${e.component}: ${e.message}`).join('; ')}`);
    components.iv_history=null;
    if(include_iv_history){try{
      const selected=components.chain;
      if(!selected||!selected.expiry||!(selected.forward>0))throw Error('The selected expiry and forward are unavailable.');
      const listed=await thalex.instruments();
      const candidates=listed.filter(i=>i.type==='option'&&i.option_type==='call'&&i.underlying===ul&&i.expiry_date===selected.expiry&&Number.isFinite(i.strike_price)&&i.strike_price>0&&new RegExp(`^${coin(ul)}-\\d{2}[A-Z]{3}\\d{2}-\\d+-C$`).test(i.instrument_name||''));
      candidates.sort((a,b)=>Math.abs(a.strike_price-selected.forward)-Math.abs(b.strike_price-selected.forward)||a.strike_price-b.strike_price);
      if(!candidates.length)throw Error(`No Thalex call is listed for ${selected.expiry}.`);
      const option=candidates[0],to=Math.floor(now()/3600000)*3600,from=to-history_days*86400;
      const compute=historyAnalysis||optionsHistoryAnalysisTools(thalex,{now})[0].handler;
      const history=await compute({instruments:[option.instrument_name],from,to,resolution:'1h',window_bars:history_window_hours,ewma_lambda:0.94,band_sigma:1});
      components.iv_history={...history,reference_exchange:venue,reference_observed_at:selected.observed_at,reference_forward_usd:selected.forward,selected_strike_usd:option.strike_price,requested_from:from,requested_to:to,selection_note:`Historical IV is for the single Thalex ${option.instrument_name} call, selected as the strike nearest the ${VENUE[venue]} reference forward for the selected expiry. It is not a constant-maturity index${venue==='deribit'?' and is not Deribit history':''}. Bands are a descriptive ${history_window_hours}-hour mean plus/minus one sample standard deviation; gaps reset the window.`};
      if(!history.rows?.some(r=>Number.isFinite(r.iv_upper_band_pct)&&Number.isFinite(r.iv_lower_band_pct)))errors.push({component:'iv_history',message:`The selected Thalex contract has insufficient contiguous history for a ${history_window_hours}-hour band.`});
    }catch(error){errors.push({component:'iv_history',message:String(error?.message||error||'Historical IV unavailable').slice(0,160)})}}
    const expiries=components.chain?.expiries||components.term?.rows?.map(row=>row.expiry)||components.skew?.expiries?.map(row=>row.expiry)||[];
    return {kind:'volatility_explorer',underlying:coin(ul),exchange:venue,expiry:components.chain?.expiry??null,expiries,components,errors,
      note:'Smile, skew and term structure are separate source reads, not an atomic market snapshot; each component names its source and observation time. Realized volatility and selected-contract historical IV use Thalex data even when option IV is from Deribit. Historical IV bands are descriptive and not a constant-maturity index. Missing components are not filled.'};
  };

  const basis = async ({ underlying = 'BTC' } = {}) => {
    const ul = underlyingOf(underlying), t = nowSec(), list = await thalex.instruments();
    const futures = list.filter(i => i.underlying === ul && i.type === 'future' && i.expiration_timestamp > t).sort((a, b) => a.expiration_timestamp - b.expiration_timestamp);
    const rows = [];
    for (const f of futures) { const q = await thalex.ticker(f.instrument_name); const T = (f.expiration_timestamp - t) / YEAR_SECONDS, b = q.mark_price - q.index; rows.push({ instrument: f.instrument_name, expiry: f.expiry_date, days: round(T * 365.25, 2), mark: round(q.mark_price, 2), index: round(q.index, 2), basis: round(b, 2), basis_pct: round(b / q.index * 100, 4), annualized_pct: round(b / q.index / T * 100, 3), open_interest: q.open_interest ?? null }); }
    const perpName = `${coin(ul)}-PERPETUAL`, p = await thalex.ticker(perpName);
    const perp = { instrument: perpName, mark: round(p.mark_price, 2), index: round(p.index, 2), premium_pct: round((p.mark_price - p.index) / p.index * 100, 4), funding_24h_annualized_pct: Number.isFinite(p.realised_funding_24h) ? round(-p.realised_funding_24h / p.index * 365.25 * 100, 3) : null, open_interest: p.open_interest ?? null };
    return head('futures_basis', ul, { index: round(p.index, 2), rows, perpetual: perp, presentation_hints: shown('futures basis curve card'),
      note: 'Basis is the futures mark minus the index; annualized divides the percentage by the years to expiry (no compounding). The perpetual line annualizes the funding realized over the last 24 hours, positive when longs pay. Marks, not trades.' });
  };

  const funding = async ({ underlying = 'BTC', days = 7 } = {}) => {
    const ul = underlyingOf(underlying), d = Math.min(90, Math.max(1, Number(days) || 7)), t = Math.floor(nowSec()), res = d <= 14 ? '1h' : '1d', step = res === '1h' ? 3600 : 86400, from = t - d * 86400;
    const [mark, idx] = [await thalex.markHistory(`${coin(ul)}-PERPETUAL`, res, from, t), await thalex.indexHistory(ul, res, from, t)];
    const byTs = new Map((idx?.index || []).map(r => [r[0], r[4]]));
    const rows = (mark?.mark || []).filter(r => Number.isFinite(r[5]) && byTs.get(r[0]) > 0).map(r => { const rate = -r[5] / byTs.get(r[0]); return { time: r[0], rate: round(rate, 10), annualized_pct: round(rate * YEAR_SECONDS / step * 100, 3) }; });
    if (!rows.length) throw new Error(`Thalex returned no ${coin(ul)} perpetual funding for the last ${d} days`);
    const carry = rows.reduce((s, r) => s + r.rate, 0), mean = rows.reduce((s, r) => s + r.annualized_pct, 0) / rows.length;
    return head('thalex_funding', ul, { instrument: `${coin(ul)}-PERPETUAL`, days: d, resolution: res, rows, cumulative_pct: round(carry * 100, 4), mean_annualized_pct: round(mean, 3), latest_annualized_pct: rows.at(-1).annualized_pct, presentation_hints: shown('perpetual funding history chart and carry card'),
      note: 'Funding per interval as a share of the index, positive when longs pay shorts; cumulative is what a long paid over the window as a percent of notional (a short received it). Annualized multiplies by intervals per year without compounding.' });
  };

  // Open interest by strike for one expiry, or by expiry, with put/call ratios and max pain (Deribit).
  const openInterest = async ({ underlying = 'BTC', expiry, days } = {}) => {
    const ul = underlyingOf(underlying), chain = await deribitChain(ul), oi = o => o.open_interest || 0, vol = o => o.volume || 0;
    const sum = (list, f, type) => list.filter(o => !type || o.type === type).reduce((s, o) => s + f(o), 0);
    const ratio = (a, b) => (b > 0 ? round(a / b, 4) : null), index = chain[0].index;
    if (expiry || Number.isFinite(days)) {
      const e = pickExpiry(chain, { expiry, days }), strikes = [...new Set(e.options.map(o => o.strike))].sort((a, b) => a - b), mp = maxPain(e.options);
      const rows = strikes.map(k => { const c = e.options.find(o => o.strike === k && o.type === 'call'), p = e.options.find(o => o.strike === k && o.type === 'put'); return { strike: k, call_oi: c ? oi(c) : 0, put_oi: p ? oi(p) : 0, call_volume: c ? vol(c) : 0, put_volume: p ? vol(p) : 0 }; }).filter(r => r.call_oi || r.put_oi);
      const callOi = sum(e.options, oi, 'call'), putOi = sum(e.options, oi, 'put');
      return head('options_open_interest', ul, { mode: 'expiry', expiry: e.expiry, days: round(e.T * 365.25, 2), forward: round(e.forward, 2), index: round(e.index, 2), rows, call_oi: round(callOi, 2), put_oi: round(putOi, 2), put_call_oi: ratio(putOi, callOi), put_call_volume: ratio(sum(e.options, vol, 'put'), sum(e.options, vol, 'call')),
        notional_usd: round((callOi + putOi) * e.index, 0), max_pain: mp?.strike ?? null, max_pain_payout_usd: mp ? round(mp.payout, 0) : null, expiries: chain.map(x => x.expiry), presentation_hints: shown('open interest by strike chart with max pain'),
        note: 'Open interest and 24-hour volume in contracts of one coin. Max pain is the listed strike at which this expiry\'s calls and puts would pay their holders the least at settlement; it describes where open interest sits, not where the price will go.' }, 'deribit');
    }
    const rows = chain.map(e => { const c = sum(e.options, oi, 'call'), p = sum(e.options, oi, 'put'), mp = maxPain(e.options); return { expiry: e.expiry, days: round(e.T * 365.25, 2), call_oi: round(c, 2), put_oi: round(p, 2), put_call_oi: ratio(p, c), notional_usd: round((c + p) * e.index, 0), max_pain: mp?.strike ?? null }; });
    const all = chain.flatMap(e => e.options), callOi = sum(all, oi, 'call'), putOi = sum(all, oi, 'put');
    return head('options_open_interest', ul, { mode: 'all', index: round(index, 2), rows, expiries: chain.map(e => e.expiry), call_oi: round(callOi, 2), put_oi: round(putOi, 2), put_call_oi: ratio(putOi, callOi), put_call_volume: ratio(sum(all, vol, 'put'), sum(all, vol, 'call')), notional_usd: round((callOi + putOi) * index, 0), presentation_hints: shown('open interest by expiry table with max pain per expiry'),
      note: 'Open interest and 24-hour volume in contracts of one coin across all listed expiries. Max pain per expiry is the strike that pays holders the least at settlement; it describes positioning, not a forecast.' }, 'deribit');
  };

  // Block trades grouped into their strategies, and large single trades, from Deribit's tape.
  const blockTrades = async ({ underlying = 'BTC', hours = 24, min_notional_usd = 0, large_trade_usd = 250000, limit } = {}) => {
    if (!deribit) throw new Error('Deribit is not configured for the desk');
    const ul = underlyingOf(underlying), tape = await deribit.trades(coin(ul), { hours }), blocks = new Map(), large = [];
    for (const t of tape.trades) {
      const leg = { instrument: t.instrument_name, ...parseInstrument(t.instrument_name), direction: t.direction, amount: t.amount, price_usd: round(t.price * t.index_price, 2), iv: Number.isFinite(t.iv) ? round(t.iv / 100, 4) : null, iv_pct: Number.isFinite(t.iv) ? round(t.iv, 2) : null, premium_usd: round(t.amount * t.price * t.index_price, 2), notional_usd: round(t.amount * t.index_price, 0), time: Math.floor(t.timestamp / 1000) };
      if (t.block_trade_id) { const b = blocks.get(t.block_trade_id) || { id: t.block_trade_id, combo: t.combo_id || null, strategy: comboName(t.combo_id) || (t.block_trade_leg_count > 1 ? 'multi-leg' : 'single option'), legs: [], time: leg.time }; b.legs.push(leg); b.time = Math.max(b.time, leg.time); blocks.set(t.block_trade_id, b); }
      else if (leg.notional_usd >= large_trade_usd) large.push(leg);
    }
    const rows = [...blocks.values()].map(b => ({ ...b, notional_usd: round(b.legs.reduce((s, l) => s + l.notional_usd, 0), 0), premium_usd: round(b.legs.reduce((s, l) => s + (l.direction === 'buy' ? 1 : -1) * l.premium_usd, 0), 2) }))
      .filter(b => b.notional_usd >= min_notional_usd).sort((a, b) => b.time - a.time);
    // Totals use every block; the rows sent keep only what the card shows and the model cites. Without an explicit
    // limit the newest blocks and the largest single trades are kept while the result fits SHAPE_BUDGET, so the model
    // reads it whole (2026-11-09: a 24-hour BTC read was 23,065 characters at 25 rows, four times the budget). An
    // explicit limit is honoured; over the budget the shaping digest and zoom_evidence take over as for any tool.
    const cap = Math.min(Math.max(1, Number.isFinite(limit) ? limit : 10), 60);
    const slim = ({ instrument, direction, amount, expiry_code, strike, type, price_usd, iv_pct }) => ({ instrument, direction, amount, expiry_code, strike, type, price_usd, iv_pct });
    const shownBlock = ({ id, combo, strategy, time, notional_usd, premium_usd, legs }) => ({ id, combo, strategy, time, notional_usd, premium_usd, legs: legs.map(slim) });
    const shownLarge = l => ({ ...slim(l), time: l.time, notional_usd: l.notional_usd, premium_usd: l.premium_usd });
    const result = head('options_block_trades', ul, { hours: round(Math.min(Math.max(hours, 0.1), 72), 2), complete: tape.complete, block_count: rows.length, block_notional_usd: round(rows.reduce((s, b) => s + b.notional_usd, 0), 0),
      strategies: Object.entries(rows.reduce((a, b) => ((a[b.strategy] = (a[b.strategy] || 0) + 1), a), {})).sort((a, b) => b[1] - a[1]).map(([name, count]) => ({ name, count })),
      blocks: rows.slice(0, cap).map(shownBlock), blocks_shown: 0, large_trade_count: large.length, large_trades: large.sort((a, b) => b.notional_usd - a.notional_usd).slice(0, Math.min(cap, 10)).map(shownLarge), large_trade_usd, presentation_hints: shown('block trade list and large trades'),
      note: `Deribit trades over the last ${round(Math.min(Math.max(hours, 0.1), 72), 2)} hours${tape.complete ? '' : ' (the tape was cut at its page limit, so the oldest trades in the window are missing)'}. Legs carry the taker's direction as Deribit reports it; a block's premium is the taker's net, paid when positive and received when negative. Notional is contracts times the index. Strategy names come from Deribit's combo codes. blocks lists the newest blocks_shown of block_count; large_trades the largest of large_trade_count.` }, 'deribit');
    // 300 characters of headroom for what the agent may add before it measures (an evidence handle, hints).
    if (!Number.isFinite(limit)) while (JSON.stringify(result).length > SHAPE_BUDGET - 300 && (result.blocks.length > 1 || result.large_trades.length > 1)) {
      if (result.large_trades.length > Math.max(1, Math.ceil(result.blocks.length / 2))) result.large_trades.pop(); else result.blocks.pop();
    }
    result.blocks_shown = result.blocks.length;
    return result;
  };

  // Deribit's DVOL index with IV rank and percentile over the window.
  const dvolTool = async ({ underlying = 'BTC', days = 365 } = {}) => {
    if (!deribit) throw new Error('Deribit is not configured for the desk');
    const ul = underlyingOf(underlying), rows = await deribit.dvol(coin(ul), { days });
    if (!rows.length) throw new Error('Deribit returned no DVOL history');
    const closes = rows.map(r => r.close), cur = closes.at(-1), hi = Math.max(...closes), lo = Math.min(...closes);
    return head('dvol_history', ul, { days: rows.length, rows, latest: cur, latest_time: rows.at(-1).time, high: hi, low: lo, iv_rank_pct: hi > lo ? round((cur - lo) / (hi - lo) * 100, 1) : null, iv_percentile_pct: round(closes.filter(c => c < cur).length / closes.length * 100, 1), presentation_hints: shown('DVOL history chart with IV rank'),
      note: 'DVOL is Deribit\'s 30-day implied volatility index, in volatility points, daily closes. IV rank places today between the window\'s low (0) and high (100); IV percentile is the share of days that closed lower.' }, 'deribit');
  };

  const legSchema = { type: 'object', additionalProperties: false, required: ['type'], properties: { type: { type: 'string', enum: ['call', 'put'] }, side: { type: 'string', enum: ['long', 'short'] },
    strike: { description: 'Strike in USD or "atm"; the nearest listed strike is used', anyOf: [{ type: 'number', minimum: 0 }, { type: 'string', enum: ['atm'] }] }, expiry: EXPIRY, days: DAYS, quantity: { type: 'number', minimum: 0.01, maximum: 1000 } } };
  const read = { readOnlyHint: true, openWorldHint: true };
  return [
    { name: 'options_payoff', description: 'Payoff and P&L of a BTC or ETH options position on Deribit or Thalex (one to six call or put legs: straddle, strangle, spread, risk reversal, butterfly): P&L at the first expiry and now, break-evens, max profit and loss, probability of profit and the combined greeks, from live marks and IVs. Use it to price a single option too ("price a 95000 call"): one leg gives its mark, greeks and payoff. A strategy shorthand (straddle/strangle/call/put with strike "atm" and days) avoids building legs.', inputSchema: object({ underlying: UNDERLYING, exchange: EXCHANGE, quantity: { type: 'number', minimum: 0.01, maximum: 1000, description: 'Underlying units per leg for a strategy shorthand (default 1); explicit legs use their own quantities' }, strategy: { type: 'string', enum: ['straddle', 'strangle', 'call', 'put'], description: 'Position shorthand when you do not supply legs: straddle (ATM call and put), strangle (call and put around the forward), or one call/put. Use it for "ETH at-the-money straddle in two weeks".' }, side: { type: 'string', enum: ['long', 'short'], description: 'Side for a strategy shorthand (default long)' }, strike: { description: 'Strike for a strategy shorthand, or "atm" (default)', anyOf: [{ type: 'number', minimum: 0 }, { type: 'string', enum: ['atm'] }] }, width_pct: { type: 'number', minimum: 0.1, maximum: 50, description: 'Strangle wing width from the forward, percent (default 5)' }, expiry: EXPIRY, days: DAYS, legs: { type: 'array', minItems: 1, maxItems: 6, items: legSchema } }, []), annotations: read, handler: payoff },
    { name: 'option_chain', description: 'One expiry of the BTC or ETH options chain on Deribit or Thalex: marks, IVs and greeks per strike for calls and puts, the volatility smile, the forward and the ATM IV. month_end_expiries names each month\'s last listed expiry, which is what "end of month" means. To price an option or a position, use options_payoff.', inputSchema: object({ underlying: UNDERLYING, exchange: EXCHANGE, expiry: EXPIRY, days: DAYS }), annotations: read, handler: chainTool },
    { name: 'vol_skew', description: 'BTC or ETH options volatility skew on Deribit or Thalex: the 25-delta (or another delta) call and put IVs, risk reversal and butterfly at fixed tenors (7 to 180 days) and per listed expiry.', inputSchema: object({ underlying: UNDERLYING, exchange: EXCHANGE, delta: { type: 'number', minimum: 5, maximum: 45 } }), annotations: read, handler: skew },
    { name: 'volatility_explorer', description: 'Use first for BTC or ETH volatility questions combining expiry structure, skew, smile or realized volatility, even if no visual is requested. Opens one coordinated explorer for a selected exchange and expiry. Each panel is a separate market read with its own provenance; partial failures are reported. Realized volatility uses Thalex index closes; historical IV bands use one explicitly identified Thalex call and are not a constant-maturity series or Deribit history.', inputSchema: object({ underlying: UNDERLYING, exchange: EXCHANGE, expiry: EXPIRY, delta: { type: 'number', minimum: 5, maximum: 45 }, include_iv_history:{type:'boolean',default:true,description:'Include selected-contract Thalex hourly IV bands (default true); false skips the history fetch.'},history_days:{type:'integer',minimum:1,maximum:30,default:7,description:'Historical lookback in days (default 7).'},history_window_hours:{type:'integer',minimum:2,maximum:288,default:12,description:'Rolling hourly observations for IV bands (default 12).'} }), annotations: read, handler: volatilityExplorer },
    { name: 'vol_term_structure', description: 'BTC or ETH implied volatility term structure on Deribit or Thalex: ATM IV for each listed expiry, the forward volatility between expiries, and 7-day and 30-day realized volatility for comparison.', inputSchema: object({ underlying: UNDERLYING, exchange: EXCHANGE }), annotations: read, handler: term },
    { name: 'futures_basis', description: 'BTC or ETH futures basis curve on Thalex: each dated future\'s premium to the index, in USD, percent and annualized, beside the perpetual\'s premium and its last-24-hour funding annualized.', inputSchema: object({ underlying: UNDERLYING }), annotations: read, handler: basis },
    { name: 'options_open_interest', description: 'BTC or ETH options open interest on Deribit: by strike for one expiry (calls and puts, with max pain and put/call ratios) or by expiry across the board; where positioning sits.', inputSchema: object({ underlying: UNDERLYING, expiry: EXPIRY, days: DAYS }), annotations: read, handler: openInterest },
    { name: 'options_block_trades', description: 'BTC or ETH options block trades on Deribit over the last hours, grouped into strategies (spreads, ratios, butterflies, straddles) with legs, size, IV and premium, plus large single trades; options flow.', inputSchema: object({ underlying: UNDERLYING, hours: { type: 'number', minimum: 0.1, maximum: 72 }, min_notional_usd: { type: 'number', minimum: 0 }, large_trade_usd: { type: 'number', minimum: 10000 }, limit: { type: 'integer', minimum: 1, maximum: 60 } }), annotations: read, handler: blockTrades },
    { name: 'dvol_history', description: 'Deribit DVOL, the BTC or ETH 30-day implied volatility index: daily history with IV rank and IV percentile over the window.', inputSchema: object({ underlying: UNDERLYING, days: { type: 'integer', minimum: 7, maximum: 1500 } }), annotations: read, handler: dvolTool },
    { name: 'thalex_funding', description: 'BTC or ETH perpetual funding history on Thalex over 1 to 90 days: the annualized rate per interval and the cumulative carry a long paid or received.', inputSchema: object({ underlying: UNDERLYING, days: { type: 'number', minimum: 1, maximum: 90 } }), annotations: read, handler: funding },
  ];
}
