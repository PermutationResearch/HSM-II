// Reuse before refetch (brief §14): Polymarket metadata is reused for two minutes and its hourly price history for five,
// with the observed_at of the read that fetched it; books stay live at 15 s.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createMarketData } from '../sources/market-data/market-data.mjs';

function fixture() {
  let clock = 1_800_000_000_000;
  const fetched = [];
  const bodies = { 'gamma-api': { events: [] }, 'prices-history': { history: [{ t: 1_799_990_000, p: 0.5 }] }, book: { bids: [], asks: [], timestamp: '1800000000000' } };
  const fetchImpl = async url => { fetched.push(String(url)); const key = Object.keys(bodies).find(k => String(url).includes(k)); return new Response(JSON.stringify(bodies[key])); };
  return { data: createMarketData({ fetchImpl, now: () => clock }), fetched, advance: ms => { clock += ms; } };
}
const count = (list, part) => list.filter(u => u.includes(part)).length;

test('market metadata is reused for two minutes and keeps the observed_at of its read', async () => {
  const f = fixture();
  const first = await f.data.searchPolymarket({ query: 'btc' });f.advance(90_000);
  const again = await f.data.searchPolymarket({ query: 'btc' });
  assert.equal(count(f.fetched, 'gamma-api'), 1, 'no second request inside two minutes');
  assert.equal(again.observed_at, first.observed_at, 'the reused answer says when it was read');
  f.advance(31_000);await f.data.searchPolymarket({ query: 'btc' });
  assert.equal(count(f.fetched, 'gamma-api'), 2, 'refetched after two minutes');
});

test('hourly price history is reused for five minutes; a book is live after 15 s', async () => {
  const f = fixture();
  await f.data.polymarketHistory({ token_id: '123' });f.advance(240_000);await f.data.polymarketHistory({ token_id: '123' });
  assert.equal(count(f.fetched, 'prices-history'), 1);
  await f.data.polymarketBook({ token_id: '123' }).catch(() => {});f.advance(16_000);await f.data.polymarketBook({ token_id: '123' }).catch(() => {});
  assert.equal(count(f.fetched, '/book'), 2, 'books are never held past 15 s');
});
