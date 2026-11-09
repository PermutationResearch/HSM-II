// Deribit reader (2026-11-09): inverse options are quoted in the coin, so marks convert to USD at the index and IV
// arrives in percent; a leg of a block that falls past a page boundary is still read; only BTC and ETH are listed.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createDeribit, currencyOf } from '../sources/deribit/deribit.mjs';

const NOW = 1_800_000_000_000;
const reply = result => new Response(JSON.stringify({ result }), { status: 200 });

test('marks convert from the coin to USD at the index; IV becomes a fraction; the forward is kept', async () => {
  const fetchImpl = async url => {
    const m = new URL(url).pathname.split('/').pop();
    if (m === 'get_instruments') return reply([{ instrument_name: 'BTC-19JAN27-100000-C', option_type: 'call', strike: 100000, expiration_timestamp: NOW + 4 * 86400000 }]);
    return reply([{ instrument_name: 'BTC-19JAN27-100000-C', mark_price: 0.025, mark_iv: 48.5, underlying_price: 100200, estimated_delivery_price: 99800, open_interest: 12, volume: 3, bid_price: 0.024, ask_price: null }]);
  };
  const [o] = await createDeribit({ fetchImpl, now: () => NOW, gapMs: 0 }).options('btc');
  assert.equal(o.mark, 0.025 * 99800);
  assert.equal(o.bid, 0.024 * 99800);
  assert.equal(o.ask, null, 'no ask stays empty, never zero');
  assert.equal(o.iv, 0.485);
  assert.equal(o.forward, 100200);
  assert.equal(o.expiry_date, new Date(NOW + 4 * 86400000).toISOString().slice(0, 10));
});

test('a page that ends inside one millisecond is read again from that millisecond, without duplicates', async () => {
  const tape = [{ trade_id: 'a', timestamp: NOW - 10 }, { trade_id: 'b', timestamp: NOW - 20 }, { trade_id: 'c', timestamp: NOW - 20 }, { trade_id: 'd', timestamp: NOW - 30 }];
  const fetchImpl = async url => { const q = new URL(url).searchParams, within = tape.filter(t => t.timestamp <= Number(q.get('end_timestamp'))); return reply({ trades: within.slice(0, 2), has_more: within.length > 2 }); };
  const r = await createDeribit({ fetchImpl, now: () => NOW, gapMs: 0 }).trades('BTC', { hours: 1 });
  assert.deepEqual(r.trades.map(t => t.trade_id), ['a', 'b', 'c', 'd']);
  assert.equal(r.complete, true);
});

test('only BTC and ETH options are listed', () => {
  assert.equal(currencyOf('ethusd'), 'ETH');
  assert.throws(() => currencyOf('SOL'), /BTC or ETH/);
});
