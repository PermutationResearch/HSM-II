// Thalex options analytics for the research chat (2026-11-09, phase 1 of the thalextech.github.io visuals): an
// option position's payoff, one expiry's chain with its smile, volatility skew and term structure, the futures basis
// curve and perpetual funding carry. Reimplemented from the textbook math, not from thalextech's (unlicensed) code.
// Every figure comes from Thalex's public data: marks, IVs and forwards from one live-feed snapshot, futures and the
// perpetual from /ticker, history from the mark and index history endpoints. Prices are Black-76 on each expiry's
// forward with zero rates (sources/thalex/thalex.mjs).
import { underlyingOf, black, probAbove, YEAR_SECONDS } from '../../research/sources/thalex/thalex.mjs';

const object = (properties, required = []) => ({ type: 'object', properties, required, additionalProperties: false });
const UNDERLYING = { type: 'string', enum: ['BTC', 'ETH'], description: 'BTC or ETH (default BTC)' };
const EXPIRY = { type: 'string', pattern: '^\\d{4}-\\d{2}-\\d{2}$', description: 'A listed expiry date (YYYY-MM-DD)' };
const DAYS = { type: 'number', minimum: 0, maximum: 400, description: 'Target days to expiry; the nearest listed expiry is used' };
const SOURCE = 'Thalex public market data';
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
  if (expiry) { const hit = chain.find(e => e.expiry === expiry); if (!hit) throw new Error(`No listed expiry ${expiry}; listed: ${chain.map(e => e.expiry).join(', ')}`); return hit; }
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
    probability_of_profit: round(Math.min(1, Math.max(0, pop)), 4), range: [round(lo, 2), round(hi, 2)], greeks: Object.fromEntries(Object.entries(greeks).map(([k, v]) => [k, round(v, 6)])) };
}

export function thalexTools(thalex, { now = () => Date.now() } = {}) {
  const nowSec = () => now() / 1000;
  async function chainOf(underlying, wanted = []) {
    const [list, snap] = await Promise.all([thalex.instruments(), thalex.optionsSnapshot(underlying)]);
    // A strike asked for by number that the feed did not carry is read once from its ticker.
    for (const name of wanted) if (!snap[name] && list.some(i => i.instrument_name === name)) { const q = await thalex.ticker(name).catch(() => null); if (q && q.iv > 0) snap[name] = { at: q.mark_timestamp, mark: q.mark_price, index: q.index, forward: q.forward, iv: q.iv, bid: q.best_bid_price ?? null, ask: q.best_ask_price ?? null }; }
    const chain = optionChain(list, snap, underlying, nowSec());
    if (!chain.length) throw new Error(`Thalex returned no live ${coin(underlying)} option marks`);
    return chain;
  }
  const head = (kind, underlying, extra) => ({ kind, source: SOURCE, underlying: coin(underlying), observed_at: Math.floor(nowSec()), ...extra });

  const payoff = async ({ underlying = 'BTC', legs = [] } = {}) => {
    const ul = underlyingOf(underlying);
    if (!Array.isArray(legs) || !legs.length || legs.length > 6) throw new Error('legs: one to six option legs');
    const list = await thalex.instruments();
    const wanted = legs.filter(l => Number.isFinite(l.strike) && l.expiry).map(l => list.find(i => i.underlying === ul && i.type === 'option' && i.expiry_date === l.expiry && i.strike_price === l.strike && i.option_type === l.type)?.instrument_name).filter(Boolean);
    const chain = await chainOf(ul, wanted), resolved = legs.map(l => resolveLeg(chain, l)), spot = chain[0].index;
    const a = payoffAnalysis(resolved, spot), net = resolved.reduce((s, l) => s + l.sign * l.qty * l.mark, 0);
    return head('options_payoff', ul, { index: round(spot, 2), first_expiry: resolved.reduce((a2, l) => (l.T < a2.T ? l : a2)).expiry,
      legs: resolved.map(l => ({ instrument: l.name, type: l.type, strike: l.strike, ...(l.requested_strike ? { requested_strike: l.requested_strike } : {}), expiry: l.expiry, side: l.side, quantity: l.qty, mark: round(l.mark, 2), iv: round(l.iv, 4), iv_pct: pct(l.iv), delta: round(black(l.type, l.forward, l.strike, l.T, l.iv).delta, 4) })),
      net_premium: round(net, 2), net_label: net >= 0 ? 'debit' : 'credit', ...a, probability_of_profit_pct: pct(a.probability_of_profit), presentation_hints: shown('options payoff card: P&L curves, break-evens, limits, greeks and legs'),
      note: 'P&L in USD per the quantities shown, from Thalex marks; curves price each leg with Black-76 at its own IV held fixed, so they show time decay, not a volatility change. The range covers three standard deviations to the first expiry; profit and loss beyond it are flagged unbounded when the curve keeps rising or falling. Probability of profit is lognormal at the average leg IV, not a forecast.' });
  };

  const chainTool = async ({ underlying = 'BTC', expiry, days } = {}) => {
    const ul = underlyingOf(underlying), chain = await chainOf(ul), e = pickExpiry(chain, { expiry, days });
    const strikes = [...new Set(e.options.map(o => o.strike))].sort((a, b) => a - b);
    const side = (o) => { if (!o) return null; const g = black(o.type, e.forward, o.strike, e.T, o.iv); return { mark: round(o.mark, 2), iv: round(o.iv, 4), iv_pct: pct(o.iv), delta: round(g.delta, 4), gamma: round(g.gamma, 8), theta: round(g.theta, 2), vega: round(g.vega, 2), bid: o.bid, ask: o.ask }; };
    const rows = strikes.map(k => ({ strike: k, call: side(e.options.find(o => o.strike === k && o.type === 'call')), put: side(e.options.find(o => o.strike === k && o.type === 'put')) }));
    return head('option_chain', ul, { expiry: e.expiry, days: round(e.T * 365.25, 2), forward: round(e.forward, 2), index: round(e.index, 2), atm_iv: round(atmIv(e), 4), atm_iv_pct: pct(atmIv(e)), expiries: chain.map(x => x.expiry), rows, presentation_hints: shown('options chain card with the volatility smile'),
      note: 'Marks and IVs from Thalex; greeks are Black-76 on the expiry forward at each option\'s own IV: delta per one unit, gamma per USD, theta in USD per day, vega in USD per volatility point.' });
  };

  const skew = async ({ underlying = 'BTC', delta = 25 } = {}) => {
    const ul = underlyingOf(underlying), chain = await chainOf(ul), d = Math.min(45, Math.max(5, Number(delta) || 25)) / 100;
    const per = chain.map(e => ({ expiry: e.expiry, T: e.T, days: round(e.T * 365.25, 2), atm: atmIv(e), call: ivAtDelta(e, 'call', d), put: ivAtDelta(e, 'put', d) }));
    const tenors = [7, 14, 30, 60, 90, 180].map(days => {
      const call = atTenor(per.map(p => ({ T: p.T, iv: p.call })), days), put = atTenor(per.map(p => ({ T: p.T, iv: p.put })), days), atm = atTenor(per.map(p => ({ T: p.T, iv: p.atm })), days);
      const rr = call !== null && put !== null ? call - put : null, fly = rr !== null && atm !== null ? (call + put) / 2 - atm : null;
      return { tenor_days: days, call_iv: round(call, 4), put_iv: round(put, 4), atm_iv: round(atm, 4), risk_reversal: round(rr, 4), butterfly: round(fly, 4), call_iv_pct: pct(call), put_iv_pct: pct(put), atm_iv_pct: pct(atm), risk_reversal_pts: pct(rr), butterfly_pts: pct(fly) };
    });
    return head('vol_skew', ul, { delta: Math.round(d * 100), index: round(chain[0].index, 2), tenors, presentation_hints: shown('volatility skew card: risk reversal and butterfly by tenor'), expiries: per.map(p => ({ expiry: p.expiry, days: p.days, atm_iv: round(p.atm, 4), call_iv: round(p.call, 4), put_iv: round(p.put, 4), risk_reversal: p.call !== null && p.put !== null ? round(p.call - p.put, 4) : null })),
      note: `Risk reversal is the ${Math.round(d * 100)}-delta call IV minus the put IV, in volatility points: negative means puts are dearer. Each expiry's wing IV is interpolated in delta; fixed tenors interpolate total variance between the listed expiries and are left empty outside them.` });
  };

  const term = async ({ underlying = 'BTC' } = {}) => {
    const ul = underlyingOf(underlying), chain = await chainOf(ul), t = Math.floor(nowSec());
    const points = chain.map(e => ({ expiry: e.expiry, T: e.T, days: round(e.T * 365.25, 2), atm_iv: atmIv(e), forward: e.forward }));
    const rows = points.map((p, i) => { const prev = points[i - 1]; const fw = prev && p.atm_iv && prev.atm_iv ? (p.atm_iv ** 2 * p.T - prev.atm_iv ** 2 * prev.T) / (p.T - prev.T) : null; const fv = fw !== null && fw > 0 ? Math.sqrt(fw) : null; return { expiry: p.expiry, days: p.days, atm_iv: round(p.atm_iv, 4), forward_vol: round(fv, 4), atm_iv_pct: pct(p.atm_iv), forward_vol_pct: pct(fv), forward: round(p.forward, 2) }; });
    let rv7 = null, rv30 = null;
    try { const hist = await thalex.indexHistory(ul, '1h', t - 31 * 86400, t); const r = hist?.index || []; rv7 = realizedVol(r, 7); rv30 = realizedVol(r, 30); } catch {}
    return head('vol_term_structure', ul, { index: round(chain[0].index, 2), rows, realized_vol_7d: round(rv7, 4), realized_vol_30d: round(rv30, 4), realized_vol_7d_pct: pct(rv7), realized_vol_30d_pct: pct(rv30), presentation_hints: shown('volatility term structure card with forward vol and realized vol'),
      note: 'ATM IV per listed expiry, interpolated at the forward. Forward vol is the volatility implied between consecutive expiries from total variance; an empty value means total variance fell, which a calendar arbitrage would exploit. Realized vol is close-to-close on hourly index closes.' });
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

  const legSchema = { type: 'object', additionalProperties: false, required: ['type'], properties: { type: { type: 'string', enum: ['call', 'put'] }, side: { type: 'string', enum: ['long', 'short'] },
    strike: { description: 'Strike in USD or "atm"; the nearest listed strike is used', anyOf: [{ type: 'number', minimum: 0 }, { type: 'string', enum: ['atm'] }] }, expiry: EXPIRY, days: DAYS, quantity: { type: 'number', minimum: 0.01, maximum: 1000 } } };
  const read = { readOnlyHint: true, openWorldHint: true };
  return [
    { name: 'options_payoff', description: 'Payoff and P&L of a BTC or ETH options position on Thalex (one to six call or put legs: straddle, strangle, spread, risk reversal, butterfly): P&L at the first expiry and now, break-evens, max profit and loss, probability of profit and the combined greeks, from live marks and IVs.', inputSchema: object({ underlying: UNDERLYING, legs: { type: 'array', minItems: 1, maxItems: 6, items: legSchema } }, ['legs']), annotations: read, handler: payoff },
    { name: 'option_chain', description: 'One expiry of the BTC or ETH options chain on Thalex: marks, IVs and greeks per strike for calls and puts, the volatility smile, the forward and the ATM IV.', inputSchema: object({ underlying: UNDERLYING, expiry: EXPIRY, days: DAYS }), annotations: read, handler: chainTool },
    { name: 'vol_skew', description: 'BTC or ETH options volatility skew on Thalex: the 25-delta (or another delta) call and put IVs, risk reversal and butterfly at fixed tenors (7 to 180 days) and per listed expiry.', inputSchema: object({ underlying: UNDERLYING, delta: { type: 'number', minimum: 5, maximum: 45 } }), annotations: read, handler: skew },
    { name: 'vol_term_structure', description: 'BTC or ETH implied volatility term structure on Thalex: ATM IV for each listed expiry, the forward volatility between expiries, and 7-day and 30-day realized volatility for comparison.', inputSchema: object({ underlying: UNDERLYING }), annotations: read, handler: term },
    { name: 'futures_basis', description: 'BTC or ETH futures basis curve on Thalex: each dated future\'s premium to the index, in USD, percent and annualized, beside the perpetual\'s premium and its last-24-hour funding annualized.', inputSchema: object({ underlying: UNDERLYING }), annotations: read, handler: basis },
    { name: 'thalex_funding', description: 'BTC or ETH perpetual funding history on Thalex over 1 to 90 days: the annualized rate per interval and the cumulative carry a long paid or received.', inputSchema: object({ underlying: UNDERLYING, days: { type: 'number', minimum: 1, maximum: 90 } }), annotations: read, handler: funding },
  ];
}
