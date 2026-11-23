import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createResearchDesk } from '../core/index.mjs';
import { createEvidenceStore } from '../core/evidence-store.mjs';

const call = (name, args) => ({ content: '', tool_calls: [{ function: { name, arguments: args } }] });
const KEY = 'integration-fixture-key';

test('a research chat reads LSE price history through the registered source and reopens retained evidence without fetching again', async () => {
  const home = mkdtempSync(join(tmpdir(), 'lse-price-chat-')); let reads = 0, desk;
  const csv = 'time,open,high,low,close,volume,trades,date\n2026-01-02 14:30:00,10,12,9,11,100,2,2026-01-02\n';
  try {
    desk = createResearchDesk({ home, env: { LSE_API_KEY: KEY }, fetchImpl: async (url, options) => {
      reads++; assert.equal(new URL(url).pathname, '/v3/export'); assert.equal(options.headers['X-API-Key'], KEY);
      return new Response(csv, { headers: { 'x-checksum-sha256': createHash('sha256').update(csv).digest('hex'), 'x-export-rows': '1', 'x-lse3-adjusted': '1' } });
    } });
    const script = [call('load_tools', { groups: ['series'] }), call('get_lse_price_history', { market: 'us_stocks', symbol: 'AAPL', from: '2026-01-02', to: '2026-01-02' }), { content: 'The requested LSE history is retained.' }];
    await desk.ask('Read London Strategic Edge AAPL daily prices for January 2, 2026.', { modelCall: async () => script.shift() ?? { content: 'The requested history is retained.' } });
    const records = desk.desk.evidence.list(); assert.equal(records.length, 1); assert.equal(records[0].tool, 'get_lse_price_history');
    const id = records[0].id; desk.close(); desk = null;
    const reopened = createEvidenceStore({ home });
    try { const result = reopened.get(id).payload; assert.equal(result.rows[0].close, 11); assert.equal(result.checksum_verified, true); assert.match(result.note, /Personal research only/); assert.ok(!JSON.stringify(result).includes(KEY)); } finally { reopened.close(); }
    assert.equal(reads, 1, 'reopening the evidence does not repeat the source read');
  } finally { desk?.close(); rmSync(home, { recursive: true, force: true }); }
});

test('a research chat discovers an exact macro code and retains its observations with units and publication-time limits', async () => {
  const home = mkdtempSync(join(tmpdir(), 'lse-macro-chat-')); let reads = 0, desk;
  const series = { code: 'CA.fixture', name: 'Synthetic Canadian macro series', country: 'CA', unit: 'percent', frequency: 'monthly', frequency_source: 'recorded' };
  try {
    desk = createResearchDesk({ home, env: { LSE_API_KEY: KEY }, fetchImpl: async url => {
      reads++; const u = new URL(url);
      if (u.pathname === '/v3/macro') return Response.json({ kind: 'observation', series: [series], count: 1, total: 1, limit: Number(u.searchParams.get('limit')), offset: 0 });
      assert.equal(u.pathname, '/v3/macro/series'); assert.equal(u.searchParams.get('code'), 'CA.fixture');
      return Response.json({ kind: 'observation', code: 'CA.fixture', columns: ['day', 'value'], rows: [{ day: '2026-01-01', value: -0.1 }] });
    } });
    const script = [call('load_tools', { groups: ['catalog', 'series'] }), call('search_lse_macro_series', { country: 'CA', query: 'inflation' }), call('get_lse_macro_series', { code: 'CA.fixture', from: '2026-01-01', to: '2026-01-31' }), { content: 'The requested macro observations and their provider units are retained.' }];
    await desk.ask('Find London Strategic Edge inflation data for Canada and read January 2026 observations.', { modelCall: async () => script.shift() ?? { content: 'The requested observations are retained.' } });
    const record = desk.desk.evidence.list().find(r => r.tool === 'get_lse_macro_series'); assert.ok(record);
    const result = desk.desk.evidence.get(record.id).payload;
    assert.equal(result.rows[0].value, -0.1); assert.equal(result.series.unit, 'percent'); assert.equal(result.source_as_of, null);
    assert.match(result.coverage.time_basis, /not release\/publication time/); assert.equal(reads, 3, 'one search, one metadata read and one history read');
  } finally { desk?.close(); rmSync(home, { recursive: true, force: true }); }
});
