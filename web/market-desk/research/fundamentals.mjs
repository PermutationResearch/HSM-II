// Point-in-time fundamentals and corporate actions (owner, 2026-11-12, item 2 of the risk-model post). Company financials
// come from SEC EDGAR company facts (XBRL), where every figure carries the date it was filed; corporate actions
// (dividends, splits) from Yahoo's chart events. A figure counts as of a date only if it was filed (or the action took
// effect) on or before that date, so a result never uses data from after the turn: no look-ahead. The tool result is
// stored as an ev_ row like any other, with its as_of. Mergers are not covered: neither source lists them.
// SEC asks clients to identify themselves; this desk sends a generic client name and no personal contact.
const UA = 'research-desk local-research-tool';

/** Which concepts make up each field; the first one a company reports wins. Flow items are per period; stock items are as of a date. */
export const FIELDS = Object.freeze({
  revenue: { tags: ['us-gaap:Revenues', 'us-gaap:RevenueFromContractWithCustomerExcludingAssessedTax', 'us-gaap:SalesRevenueNet'], flow: true },
  net_income: { tags: ['us-gaap:NetIncomeLoss'], flow: true },
  eps_diluted: { tags: ['us-gaap:EarningsPerShareDiluted'], flow: true },
  operating_cash_flow: { tags: ['us-gaap:NetCashProvidedByUsedInOperatingActivities'], flow: true },
  assets: { tags: ['us-gaap:Assets'] },
  liabilities: { tags: ['us-gaap:Liabilities'] },
  equity: { tags: ['us-gaap:StockholdersEquity'] },
  cash: { tags: ['us-gaap:CashAndCashEquivalentsAtCarryingValue'] },
  long_term_debt: { tags: ['us-gaap:LongTermDebtNoncurrent', 'us-gaap:LongTermDebt'] },
  shares_outstanding: { tags: ['dei:EntityCommonStockSharesOutstanding'] },
});
const days = (a, b) => (Date.parse(b) - Date.parse(a)) / 86_400_000;

/**
 * The value of one field as of a date: among the facts filed on or before it, the latest period (for flows, the latest
 * quarter and the latest fiscal year apart, so a year-to-date figure is never read as a quarter).
 */
export function pointInTime(facts, field, asOf) {
  const spec = FIELDS[field], known = [];
  // Every tag the field accepts, merged: a company can switch tags (Apple left us-gaap:Revenues after 2018), and the
  // newest period wins whichever tag carries it.
  for (const tag of spec.tags) {
    const [ns, name] = tag.split(':'), units = facts?.[ns]?.[name]?.units;
    if (!units) continue;
    const [unit, rows] = Object.entries(units)[0];
    for (const r of rows) if (r.filed && r.filed <= asOf && Number.isFinite(r.val)) known.push({ ...r, unit, tag });
  }
  if (!known.length) return null;
  const latest = list => [...list].sort((a, b) => (a.end < b.end ? 1 : a.end > b.end ? -1 : a.filed < b.filed ? 1 : -1))[0];
  const shape = r => r ? { value: r.val, unit: r.unit, period_start: r.start ?? null, period_end: r.end, fiscal: `${r.fy ?? ''} ${r.fp ?? ''}`.trim(), form: r.form ?? null, filed: r.filed, concept: r.tag } : null;
  if (!spec.flow) return shape(latest(known));
  const span = r => (r.start ? days(r.start, r.end) : 0), quarter = latest(known.filter(r => span(r) >= 80 && span(r) <= 100)), year = latest(known.filter(r => span(r) >= 350 && span(r) <= 380));
  return quarter || year ? { quarter: shape(quarter), fiscal_year: shape(year) } : null;
}

/** Dividends and splits that took effect on or before the date, from Yahoo chart events. */
export function corporateActions(events, asOf) {
  const cut = Date.parse(`${asOf}T23:59:59Z`) / 1000, ymd = t => new Date(t * 1000).toISOString().slice(0, 10);
  const dividends = Object.values(events?.dividends ?? {}).filter(d => d.date <= cut).sort((a, b) => a.date - b.date).map(d => ({ date: ymd(d.date), amount: d.amount }));
  const splits = Object.values(events?.splits ?? {}).filter(s => s.date <= cut).sort((a, b) => a.date - b.date).map(s => ({ date: ymd(s.date), ratio: s.splitRatio ?? `${s.numerator}:${s.denominator}` }));
  const yearAgo = new Date(cut * 1000 - 365 * 86_400_000).toISOString().slice(0, 10), ttm = dividends.filter(d => d.date > yearAgo);
  return { dividends: dividends.slice(-8), dividend_count_ttm: ttm.length, dividends_ttm: Math.round(ttm.reduce((s, d) => s + d.amount, 0) * 10000) / 10000, splits };
}

export function createFundamentals({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  const ciks = new Map(), facts = new Map();
  const json = async (url, label) => { const r = await fetchImpl(url, { headers: { 'user-agent': UA, accept: 'application/json' }, signal: AbortSignal.timeout(30000) }); if (!r.ok) throw new Error(`${label} returned HTTP ${r.status}`); return r.json(); };
  async function cikOf(symbol) {
    if (ciks.has(symbol)) return ciks.get(symbol);
    const hits = (await json(`https://efts.sec.gov/LATEST/search-index?keysTyped=${encodeURIComponent(symbol)}`, 'SEC company search'))?.hits?.hits ?? [];
    const hit = hits.find(h => String(h._source?.tickers ?? '').split(/[,\s]+/).includes(symbol));
    if (!hit) throw new Error(`SEC lists no company with ticker ${symbol}`);
    const out = { cik: String(hit._id).padStart(10, '0'), name: hit._source.entity }; ciks.set(symbol, out); return out;
  }
  async function factsOf(cik) {
    const hit = facts.get(cik); if (hit && now() - hit.at < 6 * 3_600_000) return hit.body;
    const body = await json(`https://data.sec.gov/api/xbrl/companyfacts/CIK${cik}.json`, 'SEC company facts');
    if (!body?.facts || typeof body.facts !== 'object') throw new Error('SEC company facts came back without facts; the format may have changed');
    facts.set(cik, { at: now(), body }); if (facts.size > 12) facts.delete(facts.keys().next().value);
    return body;
  }
  async function handler({ symbol, as_of } = {}) {
    if (typeof symbol !== 'string' || !/^[A-Za-z.\-]{1,10}$/.test(symbol.trim())) throw new Error('symbol is required (NVDA)');
    const s = symbol.trim().toUpperCase(), today = new Date(now()).toISOString().slice(0, 10), asOf = as_of ?? today;
    if (!/^\d{4}-\d{2}-\d{2}$/.test(asOf)) throw new Error('as_of is a date, YYYY-MM-DD');
    if (asOf > today) throw new Error('as_of cannot be after today: no look-ahead');
    const { cik, name } = await cikOf(s), body = await factsOf(cik);
    const fields = Object.fromEntries(Object.keys(FIELDS).map(f => [f, pointInTime(body.facts, f, asOf)]));
    let actions = null, actionsError = null;
    try { const r = await fetchImpl(`https://query1.finance.yahoo.com/v8/finance/chart/${encodeURIComponent(s)}?range=10y&interval=1mo&events=div%7Csplit`, { headers: { 'user-agent': 'Mozilla/5.0 research-desk' }, signal: AbortSignal.timeout(20000) }); actions = corporateActions((await r.json())?.chart?.result?.[0]?.events, asOf); } catch (e) { actionsError = String(e.message).slice(0, 160); }
    const filed = Object.values(fields).flatMap(v => (v?.filed ? [v.filed] : [v?.quarter?.filed, v?.fiscal_year?.filed])).filter(Boolean).sort();
    return { kind: 'fundamentals_snapshot', source: 'SEC EDGAR company facts (XBRL); corporate actions from Yahoo chart events', symbol: s, company: name, cik, as_of: asOf, latest_filing_used: filed.at(-1) ?? null,
      fields, corporate_actions: actions, ...(actionsError ? { corporate_actions_error: actionsError } : {}), observed_at: Math.floor(now() / 1000),
      note: 'Point in time: only figures filed, and actions effective, on or before as_of. Flows give the latest quarter and the latest fiscal year apart. Values in the units SEC reports (USD, USD/shares, shares). Mergers are not covered.' };
  }
  return { name: 'get_fundamentals', description: 'A US company\'s financials as of a date, point in time from SEC filings (revenue, net income, diluted EPS, operating cash flow for the latest quarter and fiscal year; assets, liabilities, equity, cash, long-term debt, shares outstanding), only figures filed by that date, plus dividends and splits up to it. as_of defaults to today and cannot be later.',
    inputSchema: { type: 'object', properties: { symbol: { type: 'string', maxLength: 10 }, as_of: { type: 'string', pattern: '^\\d{4}-\\d{2}-\\d{2}$' } }, required: ['symbol'], additionalProperties: false }, annotations: { readOnlyHint: true, openWorldHint: true }, handler };
}
