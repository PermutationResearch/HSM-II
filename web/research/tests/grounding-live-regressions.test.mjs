import test from 'node:test';
import assert from 'node:assert/strict';
import { createNumericReferences } from '../core/grounded-numbers.mjs';
import { checkClaims, PARTIAL_ANSWER } from '../core/claim-check.mjs';
import { createMarketData } from '../sources/market-data/market-data.mjs';

test('a book sentence keeps its bid, ask and spread without relabeling a price as a spread', async () => {
  const refs = createNumericReferences();
  const rows = refs.add('get_backpack_depth', { symbol: 'BTC_USDC', best_bid: 69213.6, best_ask: 69213.7, spread: 0.1 });
  const token = path => rows.find(row => row.path === path).token;
  const answer = await checkClaims(`BTC bid ${token('best_bid')}, ask ${token('best_ask')}, spread ${token('spread')} USDC.`, { refs });
  assert.doesNotMatch(answer.text, PARTIAL_ANSWER);
  assert.match(answer.text, /spread 0\.1 \(get_backpack_depth: spread\)/);
  assert.match((await checkClaims(`BTC spread is ${token('best_bid')} USDC.`, { refs })).text, PARTIAL_ANSWER);
});

test('historical PriceUSD values can describe endpoints but not the size of a fall', async () => {
  const refs = createNumericReferences();
  const rows = refs.add('get_free_crypto_metrics', { rows: [{ values: { PriceUSD: 100 } }, { values: { PriceUSD: 90 } }] });
  const first = rows.find(row => row.path === 'rows[0].values.PriceUSD').token;
  const last = rows.find(row => row.path === 'rows[1].values.PriceUSD').token;
  assert.doesNotMatch((await checkClaims(`BTC price fell from ${first} to ${last}.`, { refs })).text, PARTIAL_ANSWER);
  assert.doesNotMatch((await checkClaims(`The series declined from ${first} USD to ${last} USD.`, { refs })).text, PARTIAL_ANSWER);
  assert.match((await checkClaims(`The series declined from ${last} USD to ${first} USD.`, { refs })).text, PARTIAL_ANSWER);
  assert.match((await checkClaims(`BTC fell by ${first} dollars.`, { refs })).text, PARTIAL_ANSWER);
});

test('Coin Metrics reports the actual number of returned observations', async () => {
  const reader = createMarketData({ fetchImpl: async () => new Response(JSON.stringify({ data: [
    { asset: 'btc', time: '2026-01-01', PriceUSD: '100' }, { asset: 'btc', time: '2026-01-02', PriceUSD: '90' },
  ] })) });
  const result = await reader.coinMetrics({ asset: 'btc', metrics: ['PriceUSD'], limit: 1 });
  assert.equal(result.row_count, 1);
  assert.equal(result.rows.length, 1);
});

test('the standard open-interest explanation survives without allowing unsourced quantities', async () => {
  const refs = createNumericReferences();
  assert.equal((await checkClaims('Open interest counts one side of open positions.', { refs })).text, 'Open interest counts one side of open positions.');
  assert.match((await checkClaims('There is one open position.', { refs })).text, PARTIAL_ANSWER);
});

test('market question labels retain exact source identity and cannot be paired with a different market', async () => {
  const refs = createNumericReferences();
  const rows = refs.add('search_polymarket', { events: [{ markets: [
    { question: 'Will Bitcoin reach $100,000 in November?', best_bid: 0.007 },
    { question: 'Will Bitcoin reach $82,500 in November?', best_bid: 0.046 },
  ] }] });
  const label = rows.find(row => row.path === 'events[0].markets[0].question');
  const bid = rows.find(row => row.path === 'events[0].markets[0].best_bid');
  const other = rows.find(row => row.path === 'events[0].markets[1].best_bid');
  assert.ok(label, 'an exact source-backed label is available');
  const result = await checkClaims(`${label.token} Bid ${bid.token}.`, { refs });
  assert.match(result.text, /Will Bitcoin reach \$100,000 in November\?/);
  assert.doesNotMatch(result.text, PARTIAL_ANSWER);
  assert.match((await checkClaims(`${label.token} Bid ${other.token}.`, { refs })).text, PARTIAL_ANSWER);
});

test('market labels cannot bind a quote from a different search result with the same row index', async () => {
  const refs = createNumericReferences();
  const first = refs.add('search_polymarket', { events: [{ markets: [{ question: 'Will Bitcoin reach $100,000?', best_bid: 0.01 }] }] }, 'evidence-one');
  const second = refs.add('search_polymarket', { events: [{ markets: [{ question: 'Will Bitcoin reach $90,000?', best_bid: 0.02 }] }] }, 'evidence-two');
  const label = first.find(row => row.kind === 'market_label');
  const bid = second.find(row => row.path.endsWith('.best_bid'));
  assert.match((await checkClaims(`${label.token} Bid ${bid.token}.`, { refs })).text, PARTIAL_ANSWER);
});
