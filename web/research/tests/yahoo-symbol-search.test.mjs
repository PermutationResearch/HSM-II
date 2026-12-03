import test from 'node:test';
import assert from 'node:assert/strict';
import { createYahooChart } from '../sources/yahoo-chart/yahoo-chart.mjs';

test('company lookup returns provider identities beyond the starter companies without requesting news', async () => {
  const urls = [];
  const reader = createYahooChart({ fetchImpl: async url => { urls.push(new URL(url)); return { ok: true, json: async () => ({ quotes: [
    { symbol: 'ORCL', longname: 'Oracle Corporation', exchDisp: 'NYSE', quoteType: 'EQUITY' },
    { symbol: 'BRK-B', shortname: 'Berkshire Hathaway' }, { symbol: 'bad/identity' },
  ] }) }; }, now: () => 100000 });
  const result = await reader.search({ query: 'Oracle', limit: 2 });
  assert.deepEqual(result.instruments.map(item => item.symbol), ['ORCL', 'BRK-B']);
  assert.equal(result.instruments[0].name, 'Oracle Corporation');
  assert.equal(urls[0].searchParams.get('q'), 'Oracle'); assert.equal(urls[0].searchParams.get('newsCount'), '0');
  assert.equal(result.observed_at, 100);
});

test('invalid searches do not fetch and provider failures remain failures', async () => {
  let calls = 0;
  const reader = createYahooChart({ fetchImpl: async () => { calls++; return { ok: false, status: 503 }; } });
  await assert.rejects(reader.search({ query: '' }), /2–120/); assert.equal(calls, 0);
  await assert.rejects(reader.search({ query: 'Oracle' }), /503/);
});
