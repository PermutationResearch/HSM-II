// End-to-end paper harness on a simulated Sunday: collectors (fake HTTP + fake RPC) -> store -> reopen signal ->
// gates -> risk -> paper buy before 20:00 -> paper sell after the reopen -> report. No network.
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { readPublicResearch } from '../research-public.mjs';
import { openHarnessStore } from '../harness-store.mjs';
import { createHarness } from '../harness-runner.mjs';
import { DEFAULT_HARNESS_CONFIG } from '../harness-config.mjs';
import { createResearchJobs } from '../research-jobs.mjs';
import { openResearchPitStore } from '../research-pit-store.mjs';
import { ny, NVDA, poolState, futuresObs, poolObs } from './harness-fixtures.mjs';

const config = { ...DEFAULT_HARNESS_CONFIG, pools: [{ symbol: 'NVDA', token: NVDA, venue: 'v3', pool: '0x' + 'ab'.repeat(20) }], futures_map: { NVDA: 'NQ=F' } };
let clock = ny('2026-09-20T18:30'), poolMid = 200.4, quoteAt = ny('2026-09-18T19:59'), quoteMid = 200, yahooDown = false;
const hex64 = n => BigInt(n).toString(16).padStart(64, '0');
const ok = body => ({ ok: true, status: 200, headers: { get: () => null }, text: async () => JSON.stringify(body), json: async () => body });
const deployment = { contractAddress: NVDA, chainId: 4663, networkName: 'Robinhood Chain' };

async function fetchImpl(url) {
  if (url.endsWith('/rhj/assets')) return ok({ assets: [{ id: 'a', tokenSymbol: 'NVDA', tokenName: 'NVIDIA', tokenDecimals: 18, status: 'ASSET_STATUS_ACTIVE',
    currentMultiplier: '1', pendingMultiplier: '', deployments: [deployment] }] });
  if (url.endsWith('/rhj/prices')) return ok({ quotes: [{ tokenSymbol: 'NVDA', deployments: [deployment], bid: (quoteMid - 0.01).toFixed(2), ask: (quoteMid + 0.01).toFixed(2),
    currency: 'USD', isTradingHalt: false, generatedAt: new Date(quoteAt * 1000).toISOString() }] });
  if (url.includes('finance.yahoo.com')) {
    if (yahooDown) throw new Error('simulated Yahoo outage');
    const start = ny('2026-09-20T18:00');
    return ok({ chart: { result: [{ timestamp: [start], indicators: { quote: [{ close: [101] }] } }] } });
  }
  throw new Error(`unexpected fetch ${url}`);
}
async function rpc(calls) {
  // Deep pool like the live NVDA v3 pool (~$159M virtual USD reserve on 2026-09-23). On a $2M pool the same $5k
  // round trip costs ~60 bps of impact + fees and the +0.6% convergence nets about zero.
  const s = poolState({ mid: poolMid, usdReserve: 20_000_000 });
  return calls.map(c => {
    if (c.method === 'eth_getBlockByNumber') return { timestamp: '0x' + Math.floor(clock).toString(16), number: '0x10' };
    const data = c.params[0].data;
    if (data === '0x3850c7bd') return '0x' + hex64(s.sqrt_price_x96) + hex64(0);
    if (data === '0x1a686502') return '0x' + hex64(s.liquidity);
    if (data === '0xddca3f43') return '0x' + hex64(500);
    if (data === '0x7706ba52') return '0x' + hex64(0);
    return null;
  });
}

const store = openHarnessStore(':memory:');
// What the harness would have recorded on Friday before the primary market closed.
store.record([futuresObs({ close: 100, at: ny('2026-09-18T17:00') }), poolObs({ mid: 200, at: ny('2026-09-18T19:59') })]);
const logs = [];
const reportDir = mkdtempSync(join(tmpdir(), 'harness-monitor-')), reportPath = join(reportDir, 'research.json');
const researchArchive = openResearchPitStore(join(reportDir, 'pit.sqlite'));
const catalogPath = join(reportDir, 'research.sqlite');
const jobs = createResearchJobs({ dbPath: catalogPath, storePath: join(reportDir, 'unused.sqlite') });
await jobs.close();
const catalogDb = new DatabaseSync(catalogPath);
catalogDb.prepare('INSERT INTO catalog (id,name,job_id,candidate,symbol,interval,saved_at) VALUES (?,?,?,?,?,?,?)').run('signal-1', 'Test', 'job-1', JSON.stringify({ id: 0, rule: { feature: 'pool_quote_gap_bps', op: '<=', value: 0 } }), 'NVDA', JSON.stringify({ from: clock - 10000, to: clock - 10 }), clock - 5);
catalogDb.close();
writeFileSync(reportPath, JSON.stringify({ schema: 'market-desk-research/v1', status: 'exploratory', symbol: 'NVDA', generated_at: clock - 1,
  interval: { from: clock - 10000, to: clock - 2, split: clock - 3000, horizon_seconds: 3600 }, coverage: {}, baseline: { train: {}, holdout: {} },
  selection: { rule: { feature: 'pool_quote_gap_bps', op: '<=', value: 0 }, train: {}, holdout: {} } }));
const harness = createHarness({ config, store, fetchImpl, rpc, now: () => clock, log: m => logs.push(m), paceMs: 0, researchReportPath: reportPath, researchCatalogPath: catalogPath, researchArchive });

// Sunday 18:30: futures +1% since Friday, DEX +0.2% over the weekend -> expected reopen jump +0.8% -> paper buy.
let t = await harness.tick();
assert.equal(t.session, 'weekend');
assert.equal(readPublicResearch(reportPath, { now: clock }).forward.status, 'monitoring', 'the collection tick automatically starts a forward monitor');
assert.ok(researchArchive.asOf('pool', 'NVDA', clock), 'a collection tick archives the observed pool');
const checkCatalog = new DatabaseSync(catalogPath, { readOnly: true });
const catalogState = checkCatalog.prepare('SELECT snapshot FROM catalog_forward WHERE catalog_id=?').get('signal-1');
assert.ok(catalogState, 'a harness tick starts catalog monitoring');
assert.equal(JSON.parse(catalogState.snapshot).checked, 0, 'historical observations are not counted');
checkCatalog.close();
const bought = t.results.find(r => r.side === 'buy');
assert.equal(bought?.status, 'filled', JSON.stringify(t.results));
assert.equal(Math.round(bought.fill.usd), 5000, '5% of $100k');
assert.equal(harness.broker.positions().get('NVDA').signal, 'sunday_reopen_futures');
const receipt = store.decisions(0).find(d => d.status === 'approved');
assert.ok(receipt.inputs.length >= 5 && /^[0-9a-f]{64}$/.test(receipt.input_digest), 'receipt links the observations it used');

// Sunday 20:50: primary market open, quote live, pool converged +0.6% -> holding window over -> paper sell.
clock = ny('2026-09-20T20:50'); poolMid = 201.6; quoteMid = 201.6; quoteAt = clock - 5; yahooDown = true;
t = await harness.tick();
const sold = t.results.find(r => r.side === 'sell');
assert.equal(sold?.status, 'filled', JSON.stringify(t.results));
assert.equal(harness.broker.positions().size, 0);
assert.ok(sold.fill.realized_usd > 0, `the +0.6% convergence exceeds fees and impact (${sold.fill.realized_usd})`);
assert.equal(store.getState('health').futures.ok, false, 'a collector outage is recorded');
assert.ok(logs.some(m => /futures failed: simulated Yahoo outage/.test(m)), 'and logged, without failing the tick');

const report = harness.report(clock);
const pnl = report.pnl_by_signal.sunday_reopen_futures;
assert.equal(pnl.closed_trades, 1); assert.equal(pnl.wins, 1);
assert.ok(Math.abs(report.equity - (100_000 + pnl.realized_usd)) < 1e-6, 'equity = cash after the round trip');
assert.equal(report.decision_counts['sunday_reopen_futures/approved'], 2);
assert.equal(report.fills.length, 2); assert.ok(report.fills.every(f => f.model === 'single-range-constant-L/v1'));
researchArchive.close(); store.close();
rmSync(reportDir, { recursive: true, force: true });
console.log('harness-runner ok');
