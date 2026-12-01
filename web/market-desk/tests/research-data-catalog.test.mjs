// One catalog of sources and metrics, and a data check that answers with the
// engine's own coverage. The engine is faked with the research-check/v1 shape.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createDataCatalog, POLICY } from '../research/data-catalog.mjs';

const NOW = 1794110000;
const FEATURES = {
  trenches: [{ id: 'pool_quote_gap_bps', unit: 'basis_points', source: 'robinhood/rhj/prices + robinhood-chain/eth_call', warmup: 'collector-dependent', variant: 'observed' },
    { id: 'estimated_flow_15m_usd', unit: 'usd', source: 'market-desk/stocks/flow', warmup: '15 minutes' }],
  pinechart: [{ id: 'meanSpread', unit: 'binary_price', source: 'local HIP-4 recording', warmup: 'first five-minute window' }],
  thelma: [],
};

// complete: complete rows with outcomes; last: newest usable time.
function engine({ complete = 120, last = NOW - 200, available = 150, fail = {} } = {}) {
  const calls = [];
  const workspace = async (product, action, request) => {
    calls.push({ product, action, request });
    if (fail[product]) throw new Error(fail[product]);
    if (action === 'features') return { product, features: FEATURES[product] ?? [], outcome: { unit: 'modeled_return_pct' }, costs: { description: 'fees modeled' } };
    const features = Object.fromEntries(request.features.map(f => [f.id, { available, missing: 3, late: 0, warmup: 2, undefined_transform: 0 }]));
    return { schema: 'research-check/v1', product, coverage: { features, joint: { feature_complete: available, complete_with_outcomes: complete, first_at: NOW - 86400, last_at: last },
      feature_impact: request.features.map(f => ({ feature: f.id, first_available_at: NOW - 86400, last_available_at: last })) } };
  };
  return { workspace, calls };
}

const configured = { trenches: true, pinechart: true, thelma: true, ironflow_hip4: false };

test('the catalog lists live sources and each recorded product with its own metrics, in one shape', async () => {
  const { workspace } = engine();
  const catalog = await createDataCatalog({ workspace, configured, now: () => NOW }).list({ detail: true });
  const byId = Object.fromEntries(catalog.sources.map(s => [s.id, s]));
  assert.equal(catalog.schema, 'research-data-catalog/v1');
  for (const id of ['backpack', 'hyperliquid', 'polymarket', 'defillama', 'meteora']) assert.equal(byId[id].kind, 'live_api', id);
  // Coin Metrics and Bitview fetch years of daily history on request: not a snapshot (2026-11-10).
  for (const id of ['coinmetrics', 'bitview']) { assert.equal(byId[id].kind, 'history_api', id); assert.match(byId[id].history_tools, /research_free_crypto|bitcoin_chain_metric/, id); }
  assert.deepEqual(byId.trenches.metrics.map(m => m.id), ['trenches:pool_quote_gap_bps', 'trenches:estimated_flow_15m_usd']);
  assert.equal(byId.trenches.metrics[0].unit, 'basis_points');
  assert.equal(byId.pinechart.status, 'configured');
  assert.equal(byId.thelma.status, 'no_metrics', 'a ledger without timestamped facts has nothing to research yet');
  assert.equal(byId.ironflow_hip4.status, 'not_configured');
  assert.equal(byId.coinmetrics.usage_rights, 'Community license: non-commercial use');
  assert.match(byId.backpack.usage_rights, /not established/, 'rights are never invented');
  assert.match(byId.hyperliquid.provider_time, /freshness unknown/);
  for (const source of catalog.sources) for (const key of ['id', 'title', 'kind', 'status', 'cadence', 'history', 'usage_rights', 'metrics']) assert.ok(key in source, `${source.id} lacks ${key}`);
});

test('a product that fails to load is listed as unavailable with its reason, not dropped', async () => {
  const { workspace } = engine({ fail: { pinechart: 'Research source exceeds 20 MB' } });
  const catalog = await createDataCatalog({ workspace, configured, now: () => NOW }).list({ detail: true });
  const pine = catalog.sources.find(s => s.id === 'pinechart');
  assert.equal(pine.status, 'unavailable');
  assert.match(pine.error, /20 MB/);
});

test('check_data: enough fresh complete rows is usable, and the request goes to the engine as asked', async () => {
  const { workspace, calls } = engine();
  const report = await createDataCatalog({ workspace, configured, now: () => NOW }).check({ metrics: ['trenches:pool_quote_gap_bps'], symbol: 'MU', from: NOW - 3 * 86400, to: NOW - 60, evaluated_at: NOW - 60 });
  assert.equal(report.metrics[0].status, 'usable');
  assert.equal(report.metrics[0].available, 150);
  const call = calls.find(c => c.action === 'check');
  assert.deepEqual(call.request.source, { symbol: 'MU', from: NOW - 3 * 86400, to: NOW - 60 });
  assert.deepEqual(call.request.features, [{ id: 'pool_quote_gap_bps' }]);
  assert.equal(call.request.evaluated_at, NOW - 60);
});

test('check_data: thin, stale and unavailable are separate verdicts with their numbers', async () => {
  const thin = await createDataCatalog({ workspace: engine({ complete: 4 }).workspace, configured, now: () => NOW }).check({ metrics: ['trenches:pool_quote_gap_bps'] });
  assert.equal(thin.metrics[0].status, 'thin');
  assert.match(thin.metrics[0].reason, new RegExp(`^4 complete rows with outcomes, under the ${POLICY.min_complete_with_outcomes} policy minimum`));
  const stale = await createDataCatalog({ workspace: engine({ last: NOW - 120 - 43000 }).workspace, configured, now: () => NOW }).check({ metrics: ['trenches:pool_quote_gap_bps'] });
  assert.equal(stale.metrics[0].status, 'stale');
  assert.match(stale.metrics[0].reason, /43000 s old, over 900 s/);
  const none = await createDataCatalog({ workspace: engine({ available: 0, complete: 0 }).workspace, configured, now: () => NOW }).check({ metrics: ['trenches:pool_quote_gap_bps'] });
  assert.equal(none.metrics[0].status, 'unavailable');
  const unassessed = await createDataCatalog({ workspace: engine({ last: NOW - 9e6 }).workspace, configured, now: () => NOW }).check({ metrics: ['pinechart:meanSpread'] });
  assert.equal(unassessed.metrics[0].status, 'usable', 'freshness is not judged where no limit is set');
  assert.equal(unassessed.metrics[0].freshness, 'unassessed for this source');
});

test('check_data: live APIs have no stored history, and unknown or unconfigured metrics say so', async () => {
  const report = await createDataCatalog({ workspace: engine().workspace, configured, now: () => NOW })
    .check({ metrics: ['backpack:spread_bps', 'ironflow_hip4:taker_flow', 'nowhere:x', 'not an id'] });
  const byMetric = Object.fromEntries(report.metrics.map(m => [m.metric, m]));
  assert.equal(byMetric['backpack:spread_bps'].status, 'live_only');
  assert.match(byMetric['backpack:spread_bps'].reason, /needs recorded observations/);
  assert.equal(byMetric['ironflow_hip4:taker_flow'].status, 'unavailable');
  assert.equal(byMetric['nowhere:x'].status, 'unknown');
  assert.equal(byMetric['not an id'].status, 'unknown');
  await assert.rejects(createDataCatalog({ workspace: engine().workspace, configured }).check({ metrics: [] }), /at least one metric/);
});

test('check_data: a thin verdict for several metrics of one source says the count is joint', async () => {
  const report = await createDataCatalog({ workspace: engine({ complete: 0 }).workspace, configured, now: () => NOW })
    .check({ metrics: ['trenches:pool_quote_gap_bps', 'trenches:estimated_flow_15m_usd'] });
  assert.match(report.metrics[0].reason, /^0 complete rows with outcomes with all 2 trenches metrics together/);
  assert.equal(report.joint[0].metrics.length, 2);
});

test('a product whose pipeline is failing says so, with the date of its last good run', async () => {
  const failing = { status: 'failed', kind: 'postmarket', failure: 'missing_python_dependency', missing_module: 'yaml', last_success: { started_at: '2026-10-22T20:30:03Z' }, days_since_success: 16 };
  const catalog = await createDataCatalog({ workspace: engine().workspace, configured, now: () => NOW, health: { thelma: () => failing, pinechart: () => { throw new Error('logs unreadable'); } } }).list({ detail: true });
  const byId = Object.fromEntries(catalog.sources.map(s => [s.id, s]));
  assert.equal(byId.thelma.pipeline.status, 'failed');
  assert.equal(byId.thelma.pipeline.warning, 'Pipeline failing: a Python module is missing (yaml); last good run 2026-10-22 (16 days ago). Its data is only as fresh as that run.');
  assert.equal(byId.pinechart.pipeline, undefined, 'a reader that fails adds nothing rather than breaking the catalog');
  assert.equal(byId.trenches.pipeline, undefined, 'no reader, no pipeline field');
  const ok = await createDataCatalog({ workspace: engine().workspace, configured, now: () => NOW, health: { thelma: () => ({ status: 'ok', kind: 'weekly', last_success: { started_at: '2026-11-08T14:00:01Z' }, days_since_success: 0 }) } }).list({ detail: true });
  assert.deepEqual(ok.sources.find(s => s.id === 'thelma').pipeline, { status: 'ok', latest_run: 'weekly', last_success_at: '2026-11-08T14:00:01Z', days_since_success: 0 });
});

test('check_data: Coin Metrics and Bitview fetch history on request and say which tool runs the study (2026-11-10)', async () => {
  const report = await createDataCatalog({ workspace: engine().workspace, configured, now: () => NOW }).check({ metrics: ['coinmetrics:CapMVRVCur', 'bitview:mvrv'] });
  const byMetric = Object.fromEntries(report.metrics.map(m => [m.metric, m]));
  assert.equal(byMetric['coinmetrics:CapMVRVCur'].status, 'history_on_request');
  assert.match(byMetric['coinmetrics:CapMVRVCur'].reason, /research_free_crypto .*holdout/);
  assert.match(byMetric['bitview:mvrv'].reason, /bitcoin_chain_metric/);
  const loose = await createDataCatalog({ workspace: engine().workspace, configured, now: () => NOW }).check({ metrics: ['coin_metrics:CapMVRVCur', 'nowhere:x'] });
  assert.equal(loose.metrics[0].status, 'history_on_request', 'coin_metrics names the coinmetrics source');
  assert.match(loose.metrics[1].reason, /sources: .*coinmetrics/, 'an unknown source lists the real ones');
});

test('the default listing fits what the model sees and names every source, THELMA included (2026-11-10)', async () => {
  const catalog = createDataCatalog({ workspace: engine().workspace, configured, now: () => NOW });
  const brief = await catalog.list();
  assert.ok(JSON.stringify(brief).length < 6000, `the brief listing is ${JSON.stringify(brief).length} characters; a tool result shows 6,000`);
  assert.ok(brief.sources.some(s => s.id === 'thelma'), 'THELMA is listed');
  assert.equal(brief.sources[0].usage_rights, undefined, 'detail stays out of the brief listing');
  const one = await catalog.list({ source: 'coinmetrics' });
  assert.deepEqual(one.sources.map(s => s.id), ['coinmetrics']);
  assert.equal(one.sources[0].usage_rights, 'Community license: non-commercial use', 'naming a source returns its full entry');
  await assert.rejects(catalog.list({ source: 'nowhere' }), /sources: .*thelma/);
});
