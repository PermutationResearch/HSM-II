// Morpho lending markets through the public reader, with the GraphQL API faked (the only external seam), and the two
// card sources built on it.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createMorpho } from '../research/morpho.mjs';
import { createResearchCards } from '../research/research-cards.mjs';
import { selectPlaybook } from '../research/playbooks.mjs';

const NOW = Date.UTC(2026, 10, 8, 12);
const ID = '0x' + 'ab'.repeat(32);
const market = (collateral, loan, supply, borrowApy, utilization, id = ID) => ({ marketId: id, lltv: '625000000000000000', loanAsset: { symbol: loan }, collateralAsset: collateral ? { symbol: collateral } : null,
  state: { supplyAssetsUsd: supply, borrowAssetsUsd: supply * utilization, liquidityAssetsUsd: supply * (1 - utilization), utilization, supplyApy: borrowApy * utilization * 0.9, borrowApy, timestamp: NOW / 1000 } });
const MARKETS = [market('USDe', 'USDG', 360_000_000, 0.0448, 0.9), market('NVDA', 'USDG', 730_000, 0.2476, 0.86), market('bNVDA', 'USDG', 6_800, 0.0004, 0.13), market('ORBIT', 'SPCX', 12_800, 2979.9, 1), market(null, 'USDG', 50_000, 0, 0)];
function fixture() {
  const calls = [];
  const fetchImpl = async (url, init) => {
    const body = JSON.parse(init.body); calls.push(body);
    if (body.query.includes('markets(')) return { ok: true, status: 200, json: async () => ({ data: { markets: { items: MARKETS } } }) };
    if (body.query.includes('marketById')) {
      // The API returns each series newest first.
      const series = f => [1, 2, 3].map(d => ({ x: NOW / 1000 - d * 86400, y: f(d) }));
      return { ok: true, status: 200, json: async () => ({ data: { marketById: { ...market('NVDA', 'USDG', 730_000, 0.2476, 0.86), historicalState: { borrowApy: series(d => 0.2 + d / 100), supplyApy: series(d => 0.15 + d / 100), utilization: series(() => 0.9), supplyAssetsUsd: series(d => 700_000 - d) } } } }) };
    }
    return { ok: false, status: 400, json: async () => ({}) };
  };
  return { morpho: createMorpho({ fetchImpl, now: () => NOW }), calls };
}

test('markets list funded markets largest first, mark thin and fully borrowed ones, and match symbols exactly', async () => {
  const { morpho, calls } = fixture();
  const all = await morpho.markets({});
  assert.deepEqual(calls[0].variables.w, { chainId_in: [4663], supplyAssetsUsd_gte: 1000 }, 'Robinhood Chain by default, above a $1,000 floor');
  assert.deepEqual(all.markets.map(m => `${m.collateral}/${m.loan}`), ['USDe/USDG', 'NVDA/USDG', 'bNVDA/USDG', 'ORBIT/SPCX'], 'idle markets without collateral are left out');
  assert.deepEqual(all.markets.map(m => m.flags), [[], [], ['thin'], ['fully_borrowed']]);
  assert.equal(all.markets[1].lltv, 0.625);
  assert.equal(all.markets[3].rate_meaningful, false, 'a market borrowed to its limit does not show a market rate');
  const nvda = await morpho.markets({ collateral: 'nvda', chain: 'base' });
  assert.deepEqual(nvda.markets.map(m => m.collateral), ['NVDA'], 'NVDA does not match bNVDA');
  assert.deepEqual(calls[1].variables.w.chainId_in, [8453]);
  await assert.rejects(morpho.markets({ chain: 'solana' }), /chain must be one of/);
});

test('history joins the four series on their timestamps, oldest first', async () => {
  const { morpho } = fixture();
  const out = await morpho.history({ market_id: ID, days: 3 });
  const r4 = v => Math.round(v * 1e4) / 1e4;
  assert.deepEqual(out.rows.map(r => [r4(r.borrow_apy), r4(r.supply_apy)]), [[0.23, 0.18], [0.22, 0.17], [0.21, 0.16]]);
  assert.ok(out.rows[0].time < out.rows[2].time);
  assert.equal(out.current.rate_meaningful, true);
  await assert.rejects(morpho.history({ market_id: '0x12' }), /Morpho market id/);
});

test('a Morpho rates card charts borrow against supply APY in percent; a markets card lists them with the rate flag', async () => {
  const { morpho } = fixture();
  const home = mkdtempSync(join(tmpdir(), 'morpho-cards-'));
  const cards = createResearchCards({ home, now: () => NOW, runTool: async (name, args) => (name === 'get_morpho_market_history' ? morpho.history(args) : morpho.markets(args)) });
  try {
    const rates = await cards.create({ title: 'NVDA borrow rate', source: 'morpho_rates', params: { market_id: ID } }, { threadId: 't1' });
    assert.deepEqual(rates.visual.series_names, ['Borrow APY', 'Supply APY']);
    assert.deepEqual(rates.visual.rows.map(r => [r.value, r.after]), [[23, 18], [22, 17], [21, 16]]);
    const list = await cards.create({ title: 'Stock-token lending', source: 'morpho_markets', params: {} }, { threadId: 't1' });
    assert.deepEqual(list.visual.grid.records.map(r => [r.pair, r.borrow, r.flag]), [['USDe/USDG', '4.48%', 'market rate'], ['NVDA/USDG', '24.76%', 'market rate'], ['bNVDA/USDG', '0.04%', 'thin'], ['ORBIT/SPCX', '297990.00%', 'fully borrowed']]);
  } finally { cards.close(); rmSync(home, { recursive: true, force: true }); }
});

test('lending questions select the lending playbook', () => {
  assert.equal(selectPlaybook('What does it cost to borrow against NVDA on Morpho?')?.id, 'lending');
  assert.equal(selectPlaybook('Which stock tokens have the highest borrow APY?')?.id, 'lending');
});
