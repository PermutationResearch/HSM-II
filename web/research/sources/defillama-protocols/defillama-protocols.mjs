// DefiLlama protocol state (2026-11-08), no key: TVL now and its 1-day and 7-day change, TVL by chain, category and
// market cap from the protocols list (cached an hour, it is several megabytes), and fees and revenue over 24 hours,
// 7 and 30 days from the fees summary. DefiLlama's own figures and methodology.
const PROTOCOLS = 'https://api.llama.fi/protocols';
const FEES = 'https://api.llama.fi/summary/fees';
const num = v => { const n = Number(v); return Number.isFinite(n) ? n : null; };
const norm = s => String(s ?? '').toLowerCase().replace(/[^a-z0-9]+/g, '');

export function createDefillamaProtocols({ fetchImpl = fetch, now = () => Date.now(), ttlMs = 3_600_000 } = {}) {
  let cache = null;
  async function list() {
    if (cache && now() - cache.at < ttlMs) return cache.rows;
    const response = await fetchImpl(PROTOCOLS, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(30000) });
    if (!response.ok) throw new Error(`DefiLlama protocols returned HTTP ${response.status}`);
    cache = { at: now(), rows: await response.json() };
    return cache.rows;
  }
  async function fees(slug, dataType) {
    const response = await fetchImpl(`${FEES}/${encodeURIComponent(slug)}?dataType=${dataType}&excludeTotalDataChart=true&excludeTotalDataChartBreakdown=true`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(20000) });
    if (!response.ok) return null;
    const b = await response.json();
    return { h24: num(b.total24h), d7: num(b.total7d), d30: num(b.total30d), change_1d_pct: num(b.change_1d) };
  }
  async function protocol({ name } = {}) {
    const q = norm(name);
    if (!q) throw new Error('name must be a protocol such as aave or uniswap');
    const rows = await list();
    const match = rows.find(p => norm(p.slug) === q) || rows.find(p => norm(p.name) === q) || rows.filter(p => norm(p.name).includes(q) || norm(p.slug).includes(q)).sort((a, b) => (b.tvl ?? 0) - (a.tvl ?? 0))[0];
    if (!match) throw new Error(`DefiLlama lists no protocol like ${name}`);
    const chains = Object.entries(match.chainTvls || {}).filter(([k]) => !/-|borrowed|staking|pool2|vesting/i.test(k)).map(([chain, tvl]) => ({ chain, tvl: num(tvl) })).sort((a, b) => (b.tvl ?? 0) - (a.tvl ?? 0));
    const parent = match.parentProtocol ? String(match.parentProtocol).replace(/^parent#/, '') : match.slug;
    const [f, r] = await Promise.all([fees(parent, 'dailyFees'), fees(parent, 'dailyRevenue')]);
    return { kind: 'protocol_state', source: 'DefiLlama', name: match.name, slug: match.slug, category: match.category, observed_at: Math.floor(now() / 1000), tvl: num(match.tvl), borrowed: num(match.chainTvls?.borrowed), change_1d_pct: num(match.change_1d), change_7d_pct: num(match.change_7d), market_cap: num(match.mcap),
      chains: chains.slice(0, 12), fees: f, revenue: r, fees_scope: parent !== match.slug ? `the ${parent} family` : 'this protocol',
      similar: rows.filter(p => p !== match && (norm(p.name).includes(q) || norm(p.slug).includes(q))).slice(0, 5).map(p => p.slug),
      note: 'DefiLlama\'s TVL and fee figures by its own methodology; TVL excludes borrowed and staked amounts, and borrowed is the outstanding borrowing DefiLlama reports (null for protocols without it). Fees and revenue can cover the whole protocol family when DefiLlama groups versions.' };
  }
  return { protocol };
}
