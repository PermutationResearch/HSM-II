// One catalog of research data, and one answer to "is there enough usable data for this?".
//
// list(): every source the research chat can use, as one shape whatever its kind:
//   - local recordings (Trenches, Pinechart, THELMA, Ironflow HIP-4): metrics come from each
//     product's own feature definitions, through the same workspace engine the research tools use;
//   - live public APIs (Backpack, Hyperliquid, Polymarket, Coin Metrics, DefiLlama, Meteora):
//     what they provide, how far back, whether the provider stamps its own time, and the license
//     as far as this code establishes it ("not established" otherwise).
// A source is a connector entry; an MCP connector added later is one more entry of the same shape.
//
// check(): for metric ids such as "trenches:pool_quote_gap_bps", runs the engine's own coverage
// check (research-check/v1: rows after warm-up, missing, late, pending outcomes) and gives each
// metric a verdict: usable, thin (fewer complete rows with outcomes than the policy minimum),
// stale (newest usable row older than the product's freshness limit), unavailable, or live_only
// (a live API with no stored history: research needs recorded observations first).
// Read-only. Nothing here fetches from a provider.

export const CATALOG_SCHEMA = 'research-data-catalog/v1';
export const CHECK_SCHEMA = 'research-data-check/v1';
export const POLICY = Object.freeze({ min_complete_with_outcomes: 30 });
const NOT_ESTABLISHED = 'not established by this code; check the provider terms before commercial use';

const LIVE_SOURCES = Object.freeze([
  { id: 'backpack', title: 'Backpack BTC perpetual depth', access: 'public', cadence: 'read on request', history: 'none stored', provider_time: 'reported per book (microseconds)', usage_rights: NOT_ESTABLISHED, tools: ['get_backpack_depth', 'compare_venue_prices'],
    metrics: [['best_bid', 'USDC per BTC'], ['best_ask', 'USDC per BTC'], ['spread_bps', 'basis points']] },
  { id: 'hyperliquid', title: 'Hyperliquid perpetual contexts', access: 'public', cadence: 'read on request', history: 'none stored', provider_time: 'none reported; freshness unknown', usage_rights: NOT_ESTABLISHED, tools: ['get_macro_board', 'compare_venue_prices'],
    metrics: [['mid_price', 'USD'], ['mark_price', 'USD'], ['oracle_price', 'USD'], ['funding', 'rate per hour']] },
  { id: 'polymarket', title: 'Polymarket prediction markets', access: 'public', cadence: 'read on request; watches record books every few minutes', history: 'hourly outcome prices, the latest 1,000 points per outcome', provider_time: 'per history point; publication time and revisions not established', usage_rights: NOT_ESTABLISHED, tools: ['search_polymarket', 'get_polymarket_book', 'get_polymarket_price_history'],
    metrics: [['outcome_price', 'USDC per share, 0 to 1'], ['book_midpoint', 'USDC per share, 0 to 1']] },
  { id: 'coinmetrics', title: 'Coin Metrics Community', access: 'public', cadence: 'daily', history: 'up to 5,000 daily rows per call', provider_time: 'per row; publication time not established', usage_rights: 'Community license: non-commercial use', tools: ['list_free_crypto_metrics', 'get_free_crypto_metrics', 'research_free_crypto'],
    metrics: [['asset_metric', 'per metric; list them with list_free_crypto_metrics'], ['CapMVRVCur', 'MVRV ratio, BTC daily from 2010']] },
  { id: 'bitview', title: 'Bitcoin on-chain metrics (Bitview rebuild)', access: 'public', cadence: 'daily', history: 'daily from 2009', provider_time: 'per row', usage_rights: 'Bitview publishes no terms; Bitcoin Research Kit is MIT; not Glassnode data', tools: ['bitcoin_chain_metric', 'search_bitcoin_chain_metrics'],
    metrics: [['mvrv', 'ratio'], ['mvrv_z', 'z'], ['sopr', 'ratio'], ['nupl', 'ratio'], ['realized_price', 'usd']] },
  { id: 'defillama', title: 'DefiLlama chain TVL', access: 'public', cadence: 'daily', history: 'up to 100 daily rows per call', provider_time: 'per row', usage_rights: NOT_ESTABLISHED, tools: ['get_free_chain_tvl'],
    metrics: [['chain_tvl', 'USD']] },
  { id: 'daily_forecast', title: 'Daily crypto forecast (third-party, via Robinhood Trenches)', access: 'local desk server', cadence: 'refreshed every 30 minutes; one list per UTC day', history: 'today\'s list only', provider_time: 'list day stated by the source; retrieval time by the desk', usage_rights: NOT_ESTABLISHED, tools: ['get_daily_crypto_forecast'],
    metrics: [['bullish_score', 'source score, 0 to 100'], ['bearish_score', 'source score, -100 to 0']] },
  { id: 'meteora', title: 'Meteora DLMM pool by address', access: 'public', cadence: 'read on request', history: 'none stored', provider_time: 'none reported', usage_rights: NOT_ESTABLISHED, tools: ['get_meteora_dlmm_pool'],
    metrics: [['pool_price', 'quote per base'], ['pool_tvl', 'USD'], ['volume_24h', 'USD']] },
]);

const ON_REQUEST = Object.freeze({ coinmetrics: 'research_free_crypto fetches the daily rows and runs threshold studies with a holdout; list ids with list_free_crypto_metrics.', bitview: 'bitcoin_chain_metric returns the daily history; for a threshold study with a holdout use the Coin Metrics id (CapMVRVCur is MVRV) with research_free_crypto.' });
const PRODUCTS = Object.freeze([
  { id: 'trenches', title: 'Robinhood Chain stock tokens (recorded)', cadence: 'quotes and pools every minute, stock flow every 15 minutes', freshness_seconds: 900, needs_symbol: true },
  { id: 'pinechart', title: 'Pinechart HIP-4 recordings', cadence: 'per local recording', freshness_seconds: null },
  { id: 'thelma', title: 'THELMA decision ledger', cadence: 'per pipeline run', freshness_seconds: null },
  { id: 'ironflow_hip4', title: 'Ironflow HIP-4 outcome fills (imported)', cadence: 'per import', freshness_seconds: null },
]);

const METRIC_ID = /^([a-z0-9_]+):([A-Za-z0-9_.]+)$/;

const PIPELINE_FAILURE = {
  missing_python_dependency: 'a Python module is missing',
  python_exception: 'a Python error',
  stopped_without_finishing: 'it stopped before finishing',
};

// What a product's own pipeline says about its freshness (thelma-pipeline-health.mjs report), in
// a form the model and the card both read. Null when no reader is configured or it cannot see logs.
function pipelineHealth(report) {
  if (!report || !['ok', 'failed', 'incomplete'].includes(report.status)) return null;
  const last = report.last_success?.started_at ?? null;
  const age = Number.isFinite(report.days_since_success) ? report.days_since_success : null;
  const since = last ? `last good run ${last.slice(0, 10)}${age === null ? '' : ` (${age} day${age === 1 ? '' : 's'} ago)`}` : 'no successful run in the logs';
  const warning = report.status === 'failed'
    ? `Pipeline failing: ${PIPELINE_FAILURE[report.failure] ?? 'an error'}${report.missing_module ? ` (${report.missing_module})` : ''}; ${since}. Its data is only as fresh as that run.`
    : report.status === 'incomplete' ? `A pipeline run is in progress; ${since}.` : null;
  return { status: report.status, latest_run: report.kind ?? null, last_success_at: last, days_since_success: age, ...(warning ? { warning } : {}) };
}

/**
 * @param {{ workspace: (product: string, action: 'features'|'check', request: object) => Promise<object>,
 *           configured: Record<string, boolean>, now?: () => number,
 *           health?: Record<string, () => object> }} options
 *   health: per product, a reader of its pipeline's run logs (readThelmaPipelineHealth).
 */
export function createDataCatalog({ workspace, configured = {}, now = () => Date.now() / 1000, health = {} }) {
  const healthOf = id => { try { return health[id] ? pipelineHealth(health[id]()) : null; } catch { return null; } };
  const sourceRequest = (product, { symbol, from, to }) => {
    if (product !== 'trenches') return {};
    const end = Math.floor(to ?? now() - 120);
    return { source: { symbol: symbol ?? 'NVDA', from: Math.floor(from ?? end - 7 * 86400), to: end } };
  };

  // Compact by default (2026-11-10): the full catalog (10.5k characters) passed the 6,000 a tool result shows the model,
  // so later sources such as THELMA were cut off. Each source is one line of what it is and its metric ids; naming a
  // source (or detail: true) returns the full entries with cadence, rights, outcome and costs.
  async function list({ symbol, source, detail = false } = {}) {
    let sources = LIVE_SOURCES.map(source => ({
      id: source.id, title: source.title, kind: ON_REQUEST[source.id] ? 'history_api' : 'live_api', history_tools: ON_REQUEST[source.id], status: 'implemented', access: source.access, cadence: source.cadence,
      history: source.history, provider_time: source.provider_time, usage_rights: source.usage_rights, tools: source.tools,
      metrics: source.metrics.map(([name, unit]) => ({ id: `${source.id}:${name}`, unit })),
    }));
    for (const product of PRODUCTS) {
      const pipeline = healthOf(product.id);
      const entry = { id: product.id, title: product.title, kind: 'local_recording', cadence: product.cadence, history: 'recorded locally; use check_data for usable rows', usage_rights: 'local recording of the sources each metric names', tools: ['research_workspace'], ...(pipeline ? { pipeline } : {}) };
      if (!configured[product.id]) { sources.push({ ...entry, status: 'not_configured', metrics: [] }); continue; }
      try {
        const described = await workspace(product.id, 'features', sourceRequest(product.id, { symbol }));
        const features = Array.isArray(described?.features) ? described.features : [];
        sources.push({ ...entry, status: features.length ? 'configured' : 'no_metrics', outcome: described?.outcome ?? null, costs: described?.costs ?? null,
          metrics: features.map(f => ({ id: `${product.id}:${f.id}`, unit: f.unit ?? null, source: f.source ?? null, warmup: f.warmup ?? null, variant: f.variant ?? null })),
          ...(product.needs_symbol ? { note: `Metrics listed for ${symbol ?? 'NVDA'}; every stock token has the same ones.` } : {}) });
      } catch (error) {
        sources.push({ ...entry, status: 'unavailable', error: String(error?.message ?? error).slice(0, 300), metrics: [] });
      }
    }
    if (source !== undefined && !sources.some(s => s.id === source)) throw new Error(`No source named ${source}; sources: ${sources.map(s => s.id).join(', ')}`);
    const brief = s => ({ id: s.id, title: s.title, kind: s.kind, status: s.status, tools: s.tools, ...(s.history_tools ? { history_tools: s.history_tools } : {}), metrics: (s.metrics || []).map(m => ({ id: m.id })) });
    if (source !== undefined) sources = sources.filter(s => s.id === source); else if (!detail) sources = sources.map(brief);
    return { schema: CATALOG_SCHEMA, generated_at: Math.floor(now()), sources, ...(source === undefined && !detail ? { detail: 'Each source in brief; name a source for its cadence, history, usage rights, outcome and costs.' } : {}),
      note: 'Implemented means a reader exists, not that the provider is reachable now. Usage rights are as far as this code establishes them.' };
  }

  async function check({ metrics, symbol, from, to, evaluated_at } = {}) {
    if (!Array.isArray(metrics) || !metrics.length) throw new Error('Name at least one metric id from the catalog');
    const evaluatedAt = Math.floor(evaluated_at ?? now() - 120);
    const results = [], byProduct = new Map(), joints = [];
    for (const id of metrics) {
      const match = METRIC_ID.exec(String(id));
      if (!match) { results.push({ metric: id, status: 'unknown', reason: 'Not a catalog metric id (source:metric)' }); continue; }
      // coin_metrics or Coin-Metrics names the coinmetrics source (2026-11-10: a demo stopped on "No source named coin_metrics").
      const [, written, name] = match, flat = written.replace(/[_-]/g, ''), sourceId = [...LIVE_SOURCES, ...PRODUCTS].find(s => s.id === written || s.id.replace(/[_-]/g, '') === flat)?.id ?? written;
      const live = LIVE_SOURCES.find(s => s.id === sourceId);
      // Sources that fetch years of daily history on request are not snapshots (2026-11-10: a demo gave up on an MVRV
      // threshold study because check_data called Coin Metrics live-only).
      if (live && ON_REQUEST[live.id]) { results.push({ metric: id, status: 'history_on_request', reason: `${live.title}: ${live.history}. ${ON_REQUEST[live.id]}`, history: live.history, provider_time: live.provider_time }); continue; }
      if (live) {
        results.push({ metric: id, status: 'live_only', reason: `${live.title}: ${live.history}. Research needs recorded observations; a live read is a snapshot, not history.`, history: live.history, provider_time: live.provider_time });
        continue;
      }
      if (!PRODUCTS.some(p => p.id === sourceId)) { results.push({ metric: id, status: 'unknown', reason: `No source named ${sourceId}; sources: ${[...LIVE_SOURCES, ...PRODUCTS].map(s => s.id).join(', ')}` }); continue; }
      if (!byProduct.has(sourceId)) byProduct.set(sourceId, []);
      byProduct.get(sourceId).push({ id, name });
    }
    for (const [productId, wanted] of byProduct) {
      const product = PRODUCTS.find(p => p.id === productId);
      if (!configured[productId]) { for (const m of wanted) results.push({ metric: m.id, status: 'unavailable', reason: `${product.title} is not configured here` }); continue; }
      let report;
      try {
        report = await workspace(productId, 'check', { ...sourceRequest(productId, { symbol, from, to }), features: wanted.map(m => ({ id: m.name })), evaluated_at: evaluatedAt });
      } catch (error) {
        for (const m of wanted) results.push({ metric: m.id, status: 'unavailable', reason: String(error?.message ?? error).slice(0, 300) });
        continue;
      }
      const coverage = report?.coverage ?? {}, joint = coverage.joint ?? {};
      joints.push({ source: productId, metrics: wanted.map(m => m.id), feature_complete: joint.feature_complete ?? 0, complete_with_outcomes: joint.complete_with_outcomes ?? 0, first_at: joint.first_at ?? null, last_at: joint.last_at ?? null });
      for (const m of wanted) {
        const counts = coverage.features?.[m.name] ?? null;
        const impact = (coverage.feature_impact ?? []).find(f => f.feature === m.name) ?? null;
        const last = impact?.last_available_at ?? null;
        const age = last === null ? null : Math.round(evaluatedAt - last);
        let status = 'usable', reason = null;
        if (!counts || !counts.available) { status = 'unavailable'; reason = 'No usable observations in the window'; }
        else if ((joint.complete_with_outcomes ?? 0) < POLICY.min_complete_with_outcomes) { status = 'thin'; reason = `${joint.complete_with_outcomes ?? 0} complete rows with outcomes${wanted.length > 1 ? ` with all ${wanted.length} ${productId} metrics together` : ''}, under the ${POLICY.min_complete_with_outcomes} policy minimum`; }
        else if (product.freshness_seconds !== null && age !== null && age > product.freshness_seconds) { status = 'stale'; reason = `Newest usable row is ${age} s old, over ${product.freshness_seconds} s`; }
        results.push({ metric: m.id, status, reason, available: counts?.available ?? 0, missing: counts?.missing ?? null, late: counts?.late ?? null, warmup: counts?.warmup ?? null,
          first_at: impact?.first_available_at ?? null, last_at: last, age_seconds: age, freshness: product.freshness_seconds === null ? 'unassessed for this source' : `limit ${product.freshness_seconds} s` });
      }
    }
    return { schema: CHECK_SCHEMA, evaluated_at: evaluatedAt, ...(byProduct.has('trenches') ? { window: sourceRequest('trenches', { symbol, from, to }).source } : {}),
      metrics: results, joint: joints, policy: POLICY,
      note: 'Usable means enough complete rows with matured outcomes in this window, not that a rule built on them works. Thin and stale are policy lines, stated with their numbers.' };
  }

  return { list, check };
}
