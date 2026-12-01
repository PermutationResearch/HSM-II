// A deterministic Deribit public API (2026-11-09) for the options tools: two BTC expiries with open interest whose max
// pain is worked by hand, a trade tape served three trades a page (a put-spread block whose legs share a timestamp, one
// large single trade, one small one) and five DVOL closes. Served through createDeribit's fetchImpl.
import { createDeribit } from '../../research/sources/deribit/deribit.mjs';
import { NOW } from './thalex-fixture.mjs';

export const INDEX = 100_000, EXP_A = NOW + 4 * 86400000, EXP_B = NOW + 18 * 86400000;
export const EXPIRY_A = new Date(EXP_A).toISOString().slice(0, 10), FORWARD_A = 100_100;
const code = ts => { const d = new Date(ts); return `${d.getUTCDate()}${d.toLocaleString('en-US', { month: 'short', timeZone: 'UTC' }).toUpperCase()}${String(d.getUTCFullYear()).slice(2)}`; };
export const CODE_A = code(EXP_A), CODE_B = code(EXP_B);

// Expiry A open interest. Payout to holders if it settled at each strike:
//   90k: puts 95k 60x5k + 100k 30x10k = 600k;  95k: put 100k 30x5k = 150k;  100k: call 95k 10x5k = 50k;
//   105k: calls 95k 10x10k + 100k 50x5k = 350k;  110k: more again. Max pain is 100k, paying holders $50,000.
const OI_A = { call: { 90000: 0, 95000: 10, 100000: 50, 105000: 100, 110000: 40 }, put: { 90000: 80, 95000: 60, 100000: 30, 105000: 0, 110000: 0 } };
const options = [];
for (const type of ['call', 'put']) for (const [k, oi] of Object.entries(OI_A[type])) options.push({ exp: EXP_A, code: CODE_A, strike: Number(k), type, oi, forward: FORWARD_A, volume: type === 'put' ? 4 : 8 });
for (const type of ['call', 'put']) options.push({ exp: EXP_B, code: CODE_B, strike: 100000, type, oi: type === 'call' ? 20 : 10, forward: 100_400, volume: 1 });
const nameOf = o => `BTC-${o.code}-${o.strike}-${o.type === 'call' ? 'C' : 'P'}`;

// Newest first. The block's two legs share one millisecond and fall on either side of the first page boundary.
const T0 = NOW - 3600000;
export const TAPE = [
  { trade_id: 't5', timestamp: T0 + 5000, instrument_name: `BTC-${CODE_B}-100000-C`, direction: 'buy', amount: 5, price: 0.03, index_price: INDEX, iv: 52.5 },
  { trade_id: 't4', timestamp: T0 + 4000, instrument_name: `BTC-${CODE_A}-110000-C`, direction: 'sell', amount: 0.1, price: 0.001, index_price: INDEX, iv: 55 },
  { trade_id: 't3', timestamp: T0 + 3000, instrument_name: `BTC-${CODE_A}-95000-P`, direction: 'buy', amount: 10, price: 0.02, index_price: INDEX, iv: 51, block_trade_id: 'B1', block_trade_leg_count: 2, combo_id: `BTC-PS-${CODE_A}-95000_90000` },
  { trade_id: 't2', timestamp: T0 + 3000, instrument_name: `BTC-${CODE_A}-90000-P`, direction: 'sell', amount: 10, price: 0.008, index_price: INDEX, iv: 58, block_trade_id: 'B1', block_trade_leg_count: 2, combo_id: `BTC-PS-${CODE_A}-95000_90000` },
  { trade_id: 't1', timestamp: T0 + 1000, instrument_name: `BTC-${CODE_A}-100000-P`, direction: 'buy', amount: 0.5, price: 0.015, index_price: INDEX, iv: 50 },
];
export const DVOL_CLOSES = [40, 50, 60, 30, 45];

export function deribitFetch({ pageSize = 3, calls = [] } = {}) {
  return async url => {
    const u = new URL(url), method = u.pathname.split('/').pop(), q = Object.fromEntries(u.searchParams);
    calls.push([method, q]);
    let result;
    if (method === 'get_instruments') result = options.map(o => ({ instrument_name: nameOf(o), option_type: o.type, strike: o.strike, expiration_timestamp: o.exp }));
    else if (method === 'get_book_summary_by_currency') result = options.map(o => ({ instrument_name: nameOf(o), mark_price: 0.01, mark_iv: 50, underlying_price: o.forward, estimated_delivery_price: INDEX, bid_price: 0.0098, ask_price: 0.0102, open_interest: o.oi, volume: o.volume, volume_usd: o.volume * 1000 }));
    else if (method === 'get_last_trades_by_currency_and_time') { const within = TAPE.filter(t => t.timestamp <= Number(q.end_timestamp) && t.timestamp >= Number(q.start_timestamp)); result = { trades: within.slice(0, pageSize), has_more: within.length > pageSize }; }
    else if (method === 'get_volatility_index_data') result = { data: DVOL_CLOSES.map((c, i) => [NOW - (DVOL_CLOSES.length - 1 - i) * 86400000, c, c + 2, c - 2, c]), continuation: null };
    else return new Response(JSON.stringify({ error: { message: `unknown method ${method}` } }), { status: 400 });
    return new Response(JSON.stringify({ result }), { status: 200, headers: { 'content-type': 'application/json' } });
  };
}

export const deribitMarket = opts => createDeribit({ fetchImpl: deribitFetch(opts), now: () => NOW, sleep: async () => {}, gapMs: 0 });
