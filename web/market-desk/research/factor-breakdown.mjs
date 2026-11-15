// Factor breakdown (owner, 2026-11-12; method: Paleologo, Elements of Quantitative Investing, and its course slides 8-9,
// 33-34). "How much of this move is the market and how much is the asset itself" goes through one deterministic
// function, never a model guess. Time-series form: the asset's daily returns are regressed on factor returns over the
// window (OLS with an intercept). Each factor's contribution is its exposure times the factor's summed daily return; the
// asset-specific part is what the factors leave (intercept plus residual), so the parts add up to the asset's summed
// return. Variance splits into the factor share (R^2) and the idiosyncratic rest. Contribution and attribution are
// standard algebra on the slides' r = Bf + e, labelled derived; the slides do not state them.
//
// Factors are traded proxies with daily prices (Yahoo): equities use ETF spreads, crypto uses BTC and an alt basket.
// Each equity proxy is checked against the Fama-French daily factor it stands for (Ken French data library), the way a
// home-built risk model is checked against a commercial one: rho and tracking error over their last shared year, against
// thresholds fixed in reference-check.mjs. The French files lag by weeks, so the check covers a past window.
import { inflateRawSync } from 'node:zlib';
import { createYahooChart } from '../../research/sources/yahoo-chart/yahoo-chart.mjs';
import { referenceCheck } from './reference-check.mjs';

export const EQUITY_FACTORS = Object.freeze([
  { name: 'market', long: 'SPY', short: null, ff: 'Mkt-RF', excess: true },
  { name: 'size', long: 'IWM', short: 'SPY', ff: 'SMB' },
  { name: 'value', long: 'IWD', short: 'IWF', ff: 'HML' },
  { name: 'momentum', long: 'MTUM', short: 'SPY', ff: 'Mom' },
]);
export const CRYPTO_FACTORS = Object.freeze([
  { name: 'market', long: 'BTC-USD', short: null },
  { name: 'alt', long: ['ETH-USD', 'SOL-USD'], short: 'BTC-USD' },
]);
const CRYPTO = new Set(['BTC', 'ETH', 'SOL', 'HYPE', 'XRP', 'DOGE', 'ADA', 'AVAX', 'LINK', 'BNB', 'SUI', 'LTC', 'DOT', 'TRX', 'TON']);
const round = (v, d = 4) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);
const dayOf = t => new Date(t * 1000).toISOString().slice(0, 10);

/** Daily simple returns keyed by date, from dividend-adjusted closes (close when no adjusted value). */
export function dailyReturns(rows, calendar = null) {
  const out = new Map(), px = rows.map(r => [dayOf(r.time), r.adj_close ?? r.close]).filter(([, p]) => Number.isFinite(p) && p > 0).sort(([a], [b]) => a.localeCompare(b));
  const previous = calendar && new Map(calendar.slice(1).map((date, i) => [date, calendar[i]]));
  for (let i = 1; i < px.length; i++) {
    // A missing session must not turn two days' asset return into one day's
    // factor observation. Weekend and holiday intervals still match exactly.
    if (previous && previous.get(px[i][0]) !== px[i - 1][0]) continue;
    out.set(px[i][0], px[i][1] / px[i - 1][1] - 1);
  }
  return out;
}
const spread = (long, short) => { const out = new Map(); for (const [d, v] of long) { const s = short ? short.get(d) : 0; if (Number.isFinite(s)) out.set(d, v - s); } return out; };
const basket = maps => { const out = new Map(); for (const d of maps[0].keys()) { const vs = maps.map(m => m.get(d)); if (vs.every(Number.isFinite)) out.set(d, vs.reduce((a, b) => a + b, 0) / vs.length); } return out; };

/** OLS of y on X with an intercept: coefficients, standard errors, t-stats, R^2, residuals. Gaussian elimination. */
export function ols(y, X) {
  const n = y.length, k = X[0].length + 1, A = X.map(row => [1, ...row]);
  if (n <= k + 2) throw new Error(`Only ${n} shared days for ${k - 1} factors; widen the window`);
  const xtx = Array.from({ length: k }, (_, i) => Array.from({ length: k }, (_, j) => A.reduce((s, r) => s + r[i] * r[j], 0)));
  const xty = Array.from({ length: k }, (_, i) => A.reduce((s, r, t) => s + r[i] * y[t], 0));
  const inv = invert(xtx), b = inv.map(row => row.reduce((s, v, j) => s + v * xty[j], 0));
  const fit = A.map(r => r.reduce((s, v, j) => s + v * b[j], 0)), resid = y.map((v, t) => v - fit[t]), my = y.reduce((s, v) => s + v, 0) / n;
  const sse = resid.reduce((s, e) => s + e * e, 0), sst = y.reduce((s, v) => s + (v - my) ** 2, 0), s2 = sse / (n - k);
  return { b, se: inv.map((row, i) => Math.sqrt(Math.max(row[i] * s2, 0))), r2: sst > 0 ? 1 - sse / sst : null, resid };
}
function invert(m) {
  const n = m.length, a = m.map((row, i) => [...row, ...Array.from({ length: n }, (_, j) => (i === j ? 1 : 0))]);
  for (let c = 0; c < n; c++) {
    let p = c; for (let r = c + 1; r < n; r++) if (Math.abs(a[r][c]) > Math.abs(a[p][c])) p = r;
    if (Math.abs(a[p][c]) < 1e-14) throw new Error('Factor returns are collinear over this window');
    [a[c], a[p]] = [a[p], a[c]]; const piv = a[c][c]; for (let j = 0; j < 2 * n; j++) a[c][j] /= piv;
    for (let r = 0; r < n; r++) if (r !== c) { const f = a[r][c]; for (let j = 0; j < 2 * n; j++) a[r][j] -= f * a[c][j]; }
  }
  return a.map(row => row.slice(n));
}

/** The pure breakdown: asset returns and named factor returns (Maps by date) over their shared dates. */
export function factorBreakdown({ asset, factors }) {
  const dates = [...asset.keys()].filter(d => factors.every(f => Number.isFinite(f.returns.get(d)))).sort();
  if (!dates.length) throw new Error('No aligned daily return intervals; repair the price coverage or choose another window');
  const y = dates.map(d => asset.get(d)), X = dates.map(d => factors.map(f => f.returns.get(d)));
  const fit = ols(y, X), total = y.reduce((s, v) => s + v, 0);
  const rows = factors.map((f, k) => { const sum = X.reduce((s, r) => s + r[k], 0), b = fit.b[k + 1]; return { name: f.name, proxy: f.proxy, exposure: round(b, 3), t_stat: round(b / fit.se[k + 1], 2), factor_return_pct: round(sum * 100, 2), contribution_pct: round(b * sum * 100, 2) }; });
  const explained = rows.reduce((s, r) => s + r.contribution_pct, 0);
  return { days: dates.length, from: dates[0], to: dates.at(-1), total_return_pct: round(total * 100, 2), factors: rows, asset_specific_pct: round(total * 100 - explained, 2),
    variance_share: { factors: round(fit.r2, 3), asset_specific: round(1 - fit.r2, 3) }, dates, cumulative: factors.map((f, k) => { let c = 0; return X.map(r => (c += r[k], round(c * 100, 3))); }) };
}

/** Ken French's daily factors (percent per day), keyed by YYYY-MM-DD. */
export async function frenchFactors({ fetchImpl = fetch } = {}) {
  const files = { 'F-F_Research_Data_Factors_daily_CSV.zip': ['Mkt-RF', 'SMB', 'HML', 'RF'], 'F-F_Momentum_Factor_daily_CSV.zip': ['Mom'] }, out = {};
  for (const [file, cols] of Object.entries(files)) {
    const r = await fetchImpl(`https://mba.tuck.dartmouth.edu/pages/faculty/ken.french/ftp/${file}`, { headers: { 'user-agent': 'research-desk' }, signal: AbortSignal.timeout(30000) });
    if (!r.ok) throw new Error(`Ken French library returned HTTP ${r.status} for ${file}`);
    const buf = Buffer.from(await r.arrayBuffer());
    if (buf.readUInt32LE(0) !== 0x04034b50) throw new Error(`${file} is not a zip archive; the library's format may have changed`);
    const method = buf.readUInt16LE(8), size = buf.readUInt32LE(18), start = 30 + buf.readUInt16LE(26) + buf.readUInt16LE(28), body = buf.subarray(start, size ? start + size : undefined);
    for (const line of (method === 8 ? inflateRawSync(body) : body).toString('latin1').split(/\r?\n/)) {
      const m = /^\s*(\d{4})(\d{2})(\d{2}),(.*)$/.exec(line); if (!m) continue;
      const vals = m[4].split(',').map(Number), date = `${m[1]}-${m[2]}-${m[3]}`;
      cols.forEach((c, i) => { (out[c] ??= new Map()).set(date, vals[i]); });
    }
  }
  return out;
}

/** The factor_breakdown tool; data readers are injectable for tests. */
export function createFactorBreakdown({ yahoo = createYahooChart(), french = frenchFactors, now = () => Date.now(), volatility = null } = {}) {
  let ffCache = null;
  const ff = async () => { if (!ffCache || now() - ffCache.at > 86_400_000) ffCache = { at: now(), data: await french() }; return ffCache.data; };
  async function handler({ symbol, window_days = 90, asset_class } = {}) {
    if (typeof symbol !== 'string' || !symbol.trim()) throw new Error('symbol is required (NVDA, BTC)');
    const raw = symbol.trim().toUpperCase().replace(/-USD$/, ''), crypto = asset_class ? asset_class === 'crypto' : CRYPTO.has(raw);
    const window = Math.min(Math.max(Number.isInteger(window_days) ? window_days : 90, 30), 365), specs = crypto ? CRYPTO_FACTORS : EQUITY_FACTORS;
    const fetchDays = crypto ? window + 10 : Math.max(window + 10, 560), assetSymbol = crypto ? `${raw}-USD` : raw;
    const symbols = [...new Set([assetSymbol, ...specs.flatMap(f => [...[f.long].flat(), ...(f.short ? [f.short] : [])])])];
    const charts = new Map(await Promise.all(symbols.map(async symbol => [symbol, await yahoo.chart({ symbol, days: fetchDays })])));
    const calendarSource = specs[0].long, calendar = [...new Set(charts.get(calendarSource).rows.filter(r => Number.isFinite(r.adj_close ?? r.close) && (r.adj_close ?? r.close) > 0).map(r => dayOf(r.time)))].sort();
    const cache = new Map(symbols.map(symbol => [symbol, dailyReturns(charts.get(symbol).rows, calendar)])), get = symbol => cache.get(symbol);
    const factors = await Promise.all(specs.map(async f => {
      const long = Array.isArray(f.long) ? basket(await Promise.all(f.long.map(get))) : await get(f.long);
      return { ...f, proxy: [Array.isArray(f.long) ? f.long.join('+') : f.long, f.short].filter(Boolean).join(' minus '), all: spread(long, f.short ? await get(f.short) : null) };
    }));
    const self = factors.find(f => [f.long].flat().includes(crypto ? `${raw}-USD` : raw) && !f.short);
    if (self) throw new Error(`${raw} is itself the ${self.name} factor proxy, so its breakdown would be all ${self.name}; break down another asset against it`);
    const assetAll = get(assetSymbol), cutoff = new Date(now() - window * 86_400_000).toISOString().slice(0, 10);
    const inWindow = m => new Map([...m].filter(([d]) => d >= cutoff));
    const b = factorBreakdown({ asset: inWindow(assetAll), factors: factors.map(f => ({ name: f.name, proxy: f.proxy, returns: inWindow(f.all) })) });
    // Reference check per equity proxy against its Fama-French factor, over their last shared 252 days.
    let checks = {};
    if (!crypto) {
      try {
        const F = await ff(), annual = Math.sqrt(252);
        for (const f of factors) {
          const ref = F[f.ff]; if (!ref) continue;
          const days = [...f.all.keys()].filter(d => ref.has(d)).sort().slice(-252);
          const ours = days.map(d => [Date.parse(d), (f.all.get(d) * 100 - (f.excess ? F.RF.get(d) ?? 0 : 0)) * annual]), reference = days.map(d => [Date.parse(d), ref.get(d) * annual]);
          checks[f.name] = { ...referenceCheck({ series: `factor_${f.name}`, ours, reference, referenceSource: `Fama-French ${f.ff} (daily)` }), from: days[0] ?? null, to: days.at(-1) ?? null };
        }
      } catch (e) { checks = { error: `Fama-French reference unavailable: ${String(e.message).slice(0, 160)}` }; }
    }
    // The stock's forward risk beside its past attribution (2026-11-12): V-Lab's volatility, percentile and expected month move.
    const volatility_context = !crypto && volatility ? await volatility(raw).catch(() => null) : null;
    const rows = b.factors.map(r => {
      const check = checks[r.name];
      return { ...r, reference_check: crypto ? null : {
        rho: check?.rho ?? null, te_annual_pct: check?.te ?? null,
        status: check?.status ?? 'not_checked', n: check?.n ?? 0,
        reason: check?.reason ?? (check ? null : checks.error ?? 'No matching Fama-French reference series'),
        source: check?.reference ?? 'Ken French data library', thresholds: check?.thresholds ?? null,
        window: check?.from ? `${check.from} to ${check.to}` : null,
      } };
    });
    const excluded = Object.fromEntries(symbols.map(symbol => [symbol, [...dailyReturns(charts.get(symbol).rows).keys()].filter(date => date >= cutoff && !get(symbol).has(date)).length]));
    const coverage = { calendar_source: calendarSource, shared_return_days: b.days, excluded_interval_returns_by_symbol: excluded,
      note: 'Each retained return spans the same consecutive observed market-proxy sessions. This checks interval alignment, not completeness of the exchange calendar.' };
    return {
      kind: 'factor_breakdown', source: crypto ? 'Yahoo Finance daily closes (crypto)' : 'Yahoo Finance daily adjusted closes; reference Fama-French daily factors (Ken French data library)',
      symbol: raw, asset_class: crypto ? 'crypto' : 'equity', window_days: window, as_of: b.to, from: b.from, days: b.days, observed_at: Math.floor(now() / 1000),
      total_return_pct: b.total_return_pct, factors: rows, asset_specific_pct: b.asset_specific_pct, variance_share: b.variance_share,
      unverified_factors: rows.filter(r => r.reference_check?.status === 'fail').map(r => r.name),
      unchecked_factors: crypto ? [] : rows.filter(r => r.reference_check?.status === 'not_checked').map(r => r.name),
      ...(volatility_context ? { volatility_context } : !crypto ? { volatility_note: 'V-Lab volatility context unavailable; no current volatility or expected move was established by this study.' } : {}),
      ...(checks.error ? { reference_note: checks.error } : {}), coverage,
      units: { total_return_pct: 'percent: arithmetic sum of aligned daily simple returns, not compounded holding-period return', contribution_pct: 'percentage points of the arithmetic return sum', exposure: 'dimensionless OLS coefficient', variance_share: 'fraction', te_annual_pct: 'annualized percentage points' },
      limits: ['Factor attribution is a historical regression association, not causal attribution or a forecast.', 'Prices use dividend-adjusted closes where available, otherwise split-adjusted closes.', ...(!crypto ? ['Fama-French checks cover a historical shared window and do not validate current predictive accuracy.'] : [])],
      chart: { dates: b.dates, cumulative_pct: Object.fromEntries(b.factors.map((r, k) => [r.name, b.cumulative[k]])) },
      method: 'OLS of daily returns on factor-proxy returns with an intercept. Contribution = exposure x summed factor return; asset-specific = total minus factor contributions (intercept plus residual). Contributions and attribution are derived algebra on r = Bf + e (Paleologo).',
      presentation_hints: { already_displayed: 'factor grid: one small chart per factor with its reference rho and TE', note: 'The grid is on screen; state exposures and contributions, not the series.' },
    };
  }
  return {
    name: 'factor_breakdown',
    description: "Explain how much of a stock or crypto move, rise or drop was the market versus the asset itself: a historical factor attribution, not just a price chart. Use for 'How much of AMD’s drop was just the market?', 'what drove NVDA’s move?', 'market vs stock-specific return', exposures, or size/value/momentum contributions. Regresses daily returns over the requested window: equities against market (SPY), size (IWM-SPY), value (IWD-IWF), momentum (MTUM-SPY); crypto against BTC and an alt basket. Returns exposures, t-stats, summed-return contributions, the asset-specific part, variance shares, coverage and independent Fama-French proxy checks. For a price or candle chart alone use get_series; this tool answers attribution.",
    inputSchema: { type: 'object', properties: { symbol: { type: 'string', maxLength: 20 }, window_days: { type: 'integer', minimum: 30, maximum: 365 }, asset_class: { type: 'string', enum: ['equity', 'crypto'] } }, required: ['symbol'], additionalProperties: false },
    annotations: { readOnlyHint: true, openWorldHint: true }, handler,
  };
}
