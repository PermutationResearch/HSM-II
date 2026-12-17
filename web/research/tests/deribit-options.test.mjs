import test from 'node:test';
import assert from 'node:assert/strict';
import { createDeribitOptions } from '../sources/deribit/deribit.mjs';

test('options summaries preserve unavailable quotes, source time and the requested currency', async () => {
  const reader = createDeribitOptions({ now: () => 1700000000000, fetchImpl: async url => {
    assert.match(String(url), /currency=BTC/);
    return { ok: true, json: async () => ({ result: [{ instrument_name: 'BTC-29DEC23-40000-C', bid_price: null, ask_price: 0.1, mark_iv: 50, open_interest: 2, creation_timestamp: 1699999999000 }] }) };
  } });
  const data = await reader.chain({ currency: 'BTC' });
  assert.equal(data.rows[0].bid_price, null);
  assert.equal(data.rows[0].mark_iv, 50);
  assert.equal(data.observed_at, 1700000000);
  assert.match(data.source, /Deribit/);
});
