// THELMA public panels (2026-11-08): the owner's own site, thelmafinance.com, public /data views, no login. The model
// targets carry, per stock, an expected return, company, sector and evidence scores and constraints. The pipeline
// that builds them stopped in late September 2026, so every answer states the panel's as-of date and age.
// 2026-11-09: the pipeline did not stop; it builds public/data on the owner's Mac every market day. A publish step now
// commits and pushes it (the site served Sept 28 data until Nov 9). With `localDir` set to that output folder the
// reader takes whichever of the site and the local build is newer, and says which it used and the site's date.
// 2026-11-21: positioning. The pipeline's lane files (`artifactsDir`, its data/artifacts folder) hold the 13F holdings
// of the funds it tracks, FINRA off-exchange short-volume flow and SEC Form 4 insider trades. Funds and flow are Pro
// views on the site, so they are read only from those files, on a host that passes the folder. Insiders are public:
// without the folder they come from the site. Only filed facts are returned (weights and values as reported), not
// the pipeline's price-since-filing estimates.
import { readFile, stat } from 'node:fs/promises';
import { join } from 'node:path';
const BASE = 'https://www.thelmafinance.com/data';
const NO_LANES = 'THELMA\'s fund (13F) and flow views are Pro data read from the owner\'s local pipeline files; this host has no THELMA artifacts folder configured.';
const pct = v => (Number.isFinite(v) ? Math.round(v * 1e4) / 100 : null);
const num = v => (Number.isFinite(v) ? v : null);
const tally = values => { const n = new Map(); for (const v of values) if (v) n.set(v, (n.get(v) ?? 0) + 1); return [...n].sort((a, b) => b[1] - a[1]).slice(0, 3).map(([report_date, funds]) => ({ report_date, funds })); };
const aliases = s => [...new Set([s, s.replace(/[./]/g, '-'), s === 'GOOGL' ? 'GOOG' : s === 'GOOG' ? 'GOOGL' : s])];
// An answer may cite at most 48 numbers of a result (core/grounded-numbers.mjs), so rows stay short and few by default.
const flowRow = r => ({ symbol: r.symbol, dpi_pct: num(r.dpi_pct), buy_ratio: num(r.buy_ratio), signal: r.signal ?? null, dollar_volume: num(r.dollar_effective_volume), five_day_pct: num(r.five_day_pct) });

// Some filers still report 13F values in thousands of dollars (2026-11-21: Duquesne, Baupost, Intermede, Lancaster),
// which THELMA stores as dollars, so its value per share comes out near a thousandth of the stock's price. A fund
// whose median ratio of today's price to that value per share is above 200 is read as reporting in thousands.
function thousands(positions = []) {
  const ratios = positions.map(x => x.current_price / x.latest_report_price).filter(r => Number.isFinite(r) && r > 0).sort((a, b) => a - b);
  return ratios.length >= 3 && ratios[Math.floor(ratios.length / 2)] > 200;
}
function projectFunds(p) {
  const radar = p.manager_radar ?? {}, bySymbol = new Map();
  const managers = (radar.focus_managers ?? []).map(m => { const scale = thousands(m.positions) ? 1000 : 1;
    return { key: m.manager_key, name: m.manager_name, group: m.manager_group ?? null, lens: m.lens ?? null, form: m.form ?? null, report_date: m.latest_report_date ?? null, filing_date: m.latest_filing_date ?? null, filing_url: m.filing_url ?? null, position_count: num(m.position_count), top10_concentration_pct: num(m.top10_concentration_pct),
      ...(scale > 1 ? { values_note: 'This filing reports values in thousands of dollars; they are shown here in dollars.' } : {}),
      positions: (m.positions ?? []).map(x => ({ rank: x.rank ?? null, symbol: x.symbol, issuer: x.issuer ?? null, weight_pct: pct(x.fund_weight), value_usd: Number.isFinite(x.reported_amount) ? x.reported_amount * scale : null, bucket: x.bucket ?? null })) }; });
  for (const m of managers) for (const x of m.positions) if (x.symbol) { const list = bySymbol.get(x.symbol) ?? []; list.push({ fund: m.name, report_date: m.report_date, rank: x.rank, weight_pct: x.weight_pct, value_usd: x.value_usd }); bySymbol.set(x.symbol, list); }
  const consensus = r => ({ symbol: r.symbol, bucket: r.bucket ?? null, funds_holding: num(r.common_manager_count), value_usd: num(r.common_value), funds_with_puts: num(r.put_manager_count), put_value_usd: num(r.put_value), funds_with_calls: num(r.call_manager_count), call_value_usd: num(r.call_value) });
  return { managers, bySymbol, radar: radar.by_symbol ?? {}, consensus, top: (radar.top_consensus ?? []).map(consensus), options: (radar.option_watch ?? []).map(consensus),
    latest_filings: tally(managers.map(m => m.report_date)), filings_through: managers.map(m => m.filing_date).filter(Boolean).sort().at(-1) ?? null };
}

export function createThelma({ fetchImpl = fetch, now = () => Date.now(), ttlMs = 30 * 60_000, localDir = null, artifactsDir = null } = {}) {
  const cache = new Map(), lanes = new Map();
  // One lane file, parsed once per change on disk (the 13F file is about 60 MB) and kept only as its projection.
  async function lane(name, project) {
    if (!artifactsDir) return null;
    const file = join(artifactsDir, name, 'latest.json'), { mtimeMs } = await stat(file).catch(() => { throw new Error(`${NO_LANES.split(';')[0]}; ${file} is missing.`); }), hit = lanes.get(name);
    if (hit?.mtimeMs === mtimeMs) return hit.promise;
    const promise = readFile(file, 'utf8').then(text => { const body = JSON.parse(text); return { as_of: body.as_of ?? null, ...project(body.payload ?? {}) }; });
    lanes.set(name, { mtimeMs, promise });
    promise.catch(() => lanes.delete(name));
    return promise;
  }
  async function localView(name) {
    if (!localDir) return null;
    try { const body = JSON.parse(await readFile(join(localDir, `${name}.json`), 'utf8')); return body && typeof body === 'object' ? body : null; } catch { return null; }
  }
  async function view(name) {
    const [site, local] = await Promise.all([siteView(name).then(body => ({ body }), error => ({ error })), localView(name)]);
    if (site.error && !local) throw site.error;
    const siteAsOf = site.body?.as_of ?? null, localNewer = local && (site.error || String(local.as_of ?? '') > String(siteAsOf ?? ''));
    return localNewer ? { body: local, origin: 'local', site_as_of: siteAsOf } : { body: site.body, origin: 'site', site_as_of: siteAsOf };
  }
  async function siteView(name) {
    const hit = cache.get(name);
    if (hit && now() - hit.at < ttlMs) return hit.body;
    const response = await fetchImpl(`${BASE}/${name}.json`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(20000) });
    if (!response.ok) throw new Error(`THELMA ${name} returned HTTP ${response.status}`);
    const body = await response.json();
    cache.set(name, { at: now(), body });
    return body;
  }
  const rowsOf = body => (Array.isArray(body.model_targets?.rows) ? body.model_targets.rows : Array.isArray(body.rows) ? body.rows : []);
  const age = asOf => { const t = Date.parse(`${asOf}T21:00:00Z`); return Number.isFinite(t) ? Math.max(0, Math.round((now() - t) / 86400_000)) : null; };
  /** One stock's model-target row, or the top targets by expected return. */
  async function panel({ symbol, limit = 15 } = {}) {
    const { body, origin, site_as_of } = await view('model-targets'), rows = rowsOf(body), s = symbol ? String(symbol).trim().toUpperCase() : null;
    const pick = r => ({ rank: r.rank ?? null, symbol: r.symbol || r.ticker, bucket: r.bucket_label || r.bucket || null, verdict: r.verdict ?? null, sizing_verdict: r.sizing_verdict ?? null, expected_return_pct: r.expected_return_pct ?? null, probability_weighted_return_pct: r.probability_weighted_return_pct ?? null,
      company_score: r.company_score ?? null, sector_score: r.sector_score ?? null, evidence_score: r.evidence_score ?? null, model_target_weight: r.model_target_weight ?? null, max_allowed_weight: r.max_allowed_weight ?? null,
      constraints: Array.isArray(r.constraints) ? r.constraints.slice(0, 6).map(c => (typeof c === 'string' ? c : c.label || c.code || c.type)).filter(Boolean) : null });
    const chosen = s ? rows.filter(r => String(r.symbol || r.ticker).toUpperCase() === s).map(pick) : rows.map(pick).filter(r => Number.isFinite(r.expected_return_pct)).sort((a, b) => b.expected_return_pct - a.expected_return_pct).slice(0, Math.min(Math.max(limit, 1), 64));
    // A stock outside THELMA's universe is an answer, not a failure (2026-11-11): the result says so with the universe
    // size, so "64 names" can be cited instead of typed from an error message.
    const covered = !s || chosen.length > 0;
    const local = origin === 'local';
    return { kind: 'thelma_panel', source: local ? 'THELMA model targets (local pipeline build, not yet on thelmafinance.com)' : 'THELMA public model targets (thelmafinance.com)', as_of: body.as_of ?? body.model_targets?.as_of ?? null, age_days: age(body.as_of), published: !local, site_as_of, observed_at: Math.floor(now() / 1000), symbol: s, covered, universe: rows.length, targets: chosen,
      note: (covered ? '' : `THELMA's model targets cover ${rows.length} names and do not include ${s}. `) + (local ? `THELMA's own model output as of ${body.as_of}, from the pipeline's local build; thelmafinance.com still serves ${site_as_of ?? 'an older build'} because the pipeline builds without publishing. Model estimates, not measured returns.`
        : `THELMA's own model output as of ${body.as_of}${age(body.as_of) > 7 ? `, ${age(body.as_of)} days old: its pipeline has not published since` : ''}. Model estimates, not measured returns.`) };
  }
  const head = (data, extra) => ({ source: 'THELMA pipeline lane files (the owner\'s local build)', as_of: data.as_of, age_days: age(data.as_of), observed_at: Math.floor(now() / 1000), ...extra });
  const cap = (limit, fallback, max) => Math.min(Math.max(Number.isInteger(limit) ? limit : fallback, 1), max);
  /** 13F holdings of THELMA's tracked funds: the shared names, one stock's holders, or one fund's filed positions. */
  async function funds({ symbol, fund, limit } = {}) {
    const data = await lane('13f', projectFunds);
    if (!data) throw new Error(NO_LANES);
    const base = { kind: 'thelma_funds', fund_count: data.managers.length, latest_filings: data.latest_filings, filings_through: data.filings_through,
      note: '13F filings are quarterly, due 45 days after the quarter, long US positions as filed; values are as reported, not today\'s. Funds whose latest filing THELMA holds cover different quarters (latest_filings), so shared counts mix quarters.' };
    if (fund) {
      const words = String(fund).toLowerCase().split(/[^a-z0-9]+/).filter(Boolean), matches = data.managers.filter(m => words.every(w => `${m.name} ${m.key}`.toLowerCase().includes(w)));
      if (matches.length !== 1) return head(data, { ...base, mode: 'fund_matches', query: String(fund), matches: matches.slice(0, 12).map(m => m.name), funds_tracked: matches.length ? undefined : data.managers.map(m => m.name).slice(0, 40) });
      const { positions, values_note, ...m } = matches[0];
      return head(data, { ...base, mode: 'fund', fund: m.name, ...(values_note ? { values_note } : {}), group: m.group, lens: m.lens, form: m.form, report_date: m.report_date, filing_date: m.filing_date, filing_url: m.filing_url, position_count: m.position_count, top10_concentration_pct: m.top10_concentration_pct, rows: positions.slice(0, cap(limit, 10, 50)).map(({ rank, ...x }) => x) });
    }
    if (symbol) {
      const asked = String(symbol).trim().toUpperCase(), s = aliases(asked).find(x => data.bySymbol.has(x) || data.radar[x]);
      if (!s) return head(data, { ...base, mode: 'stock', symbol: asked, covered: false, note: `None of the ${data.managers.length} tracked funds reports ${asked} in its latest 13F. ${base.note}` });
      const holders = [...(data.bySymbol.get(s) ?? [])].sort((a, b) => (b.value_usd ?? 0) - (a.value_usd ?? 0)), r = data.radar[s];
      return head(data, { ...base, mode: 'stock', symbol: s, covered: true, ...(r ? data.consensus(r) : { funds_holding: holders.length }), put_holders: r?.put_managers?.slice(0, 12) ?? [], call_holders: r?.call_managers?.slice(0, 12) ?? [], rows: holders.slice(0, cap(limit, 10, 50)) });
    }
    const lean = ({ put_value_usd, call_value_usd, ...r }) => r;
    return head(data, { ...base, mode: 'consensus', rows: data.top.slice(0, cap(limit, 8, 20)).map(lean), option_watch: data.options.slice(0, 3).map(r => ({ symbol: r.symbol, funds_with_puts: r.funds_with_puts, funds_with_calls: r.funds_with_calls })) });
  }
  /** FINRA Reg SHO off-exchange flow: one stock's buy/sell proxy, or the market read with the most bought and sold. */
  async function flow({ symbol, limit } = {}) {
    const data = await lane('flow', p => ({ flow: p.institutional_flow ?? {} }));
    if (!data) throw new Error(NO_LANES);
    const f = data.flow, rule = f.signal_modes?.[f.default_signal_mode ?? 'squeeze_metrics'] ?? null;
    const base = { kind: 'thelma_flow', period_start: f.period_start ?? null, period_end: f.period_end ?? null, period_days: num(f.period_days), rule: rule && { label: rule.label, buy: rule.buy_rule, sell: rule.sell_rule },
      note: 'FINRA Reg SHO TRF volume: short volume is the buy-side proxy (dealers shorting to fill buyers), the rest the sell proxy; short-exempt volume excluded. A lean, not a forecast.' };
    if (symbol) {
      const asked = String(symbol).trim().toUpperCase(), s = aliases(asked).find(x => f.by_symbol?.[x]), r = s && f.by_symbol[s];
      return head(data, { ...base, mode: 'stock', symbol: s || asked, covered: Boolean(r), ...(r ? { ...flowRow(r), last_price: num(r.last_price), net_buy_volume: num(r.net_buy_volume), bought_volume: num(r.bought_volume), sold_volume: num(r.sold_volume), interpretation: r.interpretation ?? null } : {}) });
    }
    // What is being bought and sold now: the most and least bought among the most traded names (market_wide, the
    // pipeline's pool of about 100), else its whole watchlist, and its theme boards (volatility ETPs, bitcoin stocks).
    const m = f.market_summary ?? {}, n = cap(limit, 5, 25), wide = f.market_wide?.most_bought ? f.market_wide : f.watchlist ?? {}, brief = r => ({ symbol: r.symbol, dpi_pct: num(r.dpi_pct), signal: r.signal ?? null });
    return head(data, { ...base, mode: 'market', market: { dpi_pct: num(m.dpi_share_pct), dix_dollar_pct: num(m.dix_dollar_pct), signal: m.signal ?? null, total_volume: num(m.total_volume), net_buy_volume: num(m.net_buying_proxy) },
      pool: wide === f.market_wide ? `the ${num(wide.pool_size) ?? 'most'} most traded names` : 'THELMA\'s watchlist',
      most_bought: (wide.most_bought ?? []).slice(0, n).map(flowRow), most_sold: (wide.most_sold ?? []).slice(0, n).map(flowRow),
      themes: Object.values(f.thematic ?? {}).filter(t => t && t.label).map(t => ({ label: t.label, most_bought: (t.most_bought ?? []).slice(0, 3).map(brief), most_sold: (t.most_sold ?? []).slice(0, 3).map(brief) })) });
  }
  /** SEC Form 4 insider transactions THELMA collected, newest first; lane file when present, else the public view. */
  async function insiders({ symbol, limit } = {}) {
    const local = await lane('insiders', p => p).catch(() => null), body = local ?? (await view('insiders')).body, it = body.insider_trading ?? {};
    const s = symbol ? String(symbol).trim().toUpperCase() : null, all = (body.transactions ?? it.transactions ?? []).filter(t => !s || t.symbol === s);
    const rows = all.sort((a, b) => String(b.transaction_date).localeCompare(String(a.transaction_date))).slice(0, cap(limit, 10, 80)).map(t => ({ date: t.transaction_date ?? null, symbol: t.symbol, owner: t.reporting_owner ?? null, role: t.officer_title || (t.owner_roles ?? []).join(', ') || null,
      direction: t.direction ?? null, type: t.transaction_label ?? null, open_market: Boolean(t.open_market), shares: num(t.shares), price: num(t.price_per_share), value_usd: num(t.dollar_value), filing_url: t.filing_url ?? null }));
    const asOf = it.as_of ?? body.as_of ?? null;
    return { kind: 'thelma_insiders', source: local ? 'THELMA pipeline lane files (SEC Form 4)' : 'THELMA public insiders view (SEC Form 4)', as_of: asOf, age_days: age(asOf), observed_at: Math.floor(now() / 1000), symbol: s,
      lookback_days: num(it.lookback_days), issuers_checked: num(it.checked_symbol_count), open_market_transactions: num(it.open_market_transaction_count), buys: all.filter(t => t.direction === 'buy').length, sells: all.filter(t => t.direction === 'sell').length, rows,
      note: `${typeof it.summary === 'string' ? `${it.summary} ` : ''}THELMA checks Form 4 filings for its own watch universe only, so a stock outside it shows no rows.` };
  }
  return { panel, funds, flow, insiders };
}

export function createTools({ fetchImpl = fetch, thelmaArtifacts = null, thelmaLocalDir = null } = {}) {
  const thelma = createThelma({ fetchImpl, artifactsDir: thelmaArtifacts, localDir: thelmaLocalDir });
  return [{ name: 'thelma_positioning', description: 'Read THELMA\'s positioning data (the owner\'s pipeline). view funds: the 13F holdings of the hedge funds THELMA tracks (Druckenmiller, Ackman, Tepper, Coatue and about 100 more): with symbol, which funds hold it, their weights and how many report puts or calls; with fund (a name), that fund\'s filed positions and weights; with neither, the stocks most funds share. view flow: FINRA off-exchange short-volume flow (dark-pool buy/sell lean) for one stock or the most bought and sold. view insiders: SEC Form 4 insider buys and sells, optionally for one stock. 13F is quarterly and filed up to 45 days late.',
    inputSchema: { type: 'object', properties: { view: { type: 'string', enum: ['funds', 'flow', 'insiders'] }, symbol: { type: 'string', maxLength: 10 }, fund: { type: 'string', maxLength: 60, description: 'A fund or manager name, for view funds' }, limit: { type: 'integer', minimum: 1, maximum: 80 } }, required: ['view'], additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: true }, handler: async ({ view, ...args }) => { if (!['funds', 'flow', 'insiders'].includes(view)) throw new Error('view must be funds, flow or insiders'); return thelma[view](args); } }];
}
