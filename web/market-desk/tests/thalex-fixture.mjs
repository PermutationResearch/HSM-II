// A deterministic Thalex market for tests (2026-11-09): BTC index 100,000, one expiry 30 days out with forward
// 100,500 and a put-skewed smile, two dated futures, a perpetual and 48 hours of funding. Marks are Black-76 at the
// smile, so every figure the analytics derive can be checked exactly.
import { black, YEAR_SECONDS } from '../../research/sources/thalex/thalex.mjs';

export const NOW = 1_800_000_000_000, NOW_S = NOW / 1000, INDEX = 100_000, FORWARD = 100_500;
export const EXPIRY = '2027-01-14', EXP_TS = NOW_S + 30 * 86400, EXPIRY2 = '2027-03-15', EXP2_TS = NOW_S + 90 * 86400;
const smile = (K, F) => 0.5 + 1.5 * Math.log(F / K) ** 2 - 0.3 * Math.log(K / F);
const strikes = [80000, 85000, 90000, 95000, 100000, 105000, 110000, 115000, 120000];
export function market({ missing = [] } = {}) {
  const instruments = [], snapshot = {};
  for (const [date, ts, F] of [[EXPIRY, EXP_TS, FORWARD], [EXPIRY2, EXP2_TS, FORWARD * 1.01]]) for (const K of strikes) for (const type of ['call', 'put']) {
    const name = `BTC-${date}-${K}-${type[0].toUpperCase()}`, iv = smile(K, F) + (ts === EXP2_TS ? 0.03 : 0);
    instruments.push({ instrument_name: name, underlying: 'BTCUSD', type: 'option', option_type: type, expiry_date: date, expiration_timestamp: ts, strike_price: K });
    if (!missing.includes(name)) snapshot[name] = { at: NOW_S, mark: black(type, F, K, (ts - NOW_S) / YEAR_SECONDS, iv).value, index: INDEX, forward: F, iv, bid: null, ask: null };
  }
  instruments.push({ instrument_name: 'BTC-14JAN27', underlying: 'BTCUSD', type: 'future', expiry_date: EXPIRY, expiration_timestamp: EXP_TS },
    { instrument_name: 'BTC-15MAR27', underlying: 'BTCUSD', type: 'future', expiry_date: EXPIRY2, expiration_timestamp: EXP2_TS },
    { instrument_name: 'BTC-PERPETUAL', underlying: 'BTCUSD', type: 'perpetual' });
  const tickers = { 'BTC-14JAN27': { mark_price: 100500, index: INDEX, open_interest: 3 }, 'BTC-15MAR27': { mark_price: 101500, index: INDEX, open_interest: 1 },
    'BTC-PERPETUAL': { mark_price: 100050, index: INDEX, realised_funding_24h: -20, open_interest: 9 } };
  const calls = [];
  const thalex = {
    calls,
    instruments: async () => instruments,
    optionsSnapshot: async () => ({ ...snapshot }),
    ticker: async name => { calls.push(['ticker', name]); if (tickers[name]) return tickers[name]; const i = instruments.find(x => x.instrument_name === name); const F = i.expiry_date === EXPIRY ? FORWARD : FORWARD * 1.01, T = (i.expiration_timestamp - NOW_S) / YEAR_SECONDS, iv = smile(i.strike_price, F) + (i.expiry_date === EXPIRY2 ? 0.03 : 0); return { mark_price: black(i.option_type, F, i.strike_price, T, iv).value, mark_timestamp: NOW_S, index: INDEX, forward: F, iv }; },
    // 48 hourly rows: a long paid 2 USD per interval for the first day, 1 USD for the second.
    markHistory: async () => ({ mark: Array.from({ length: 48 }, (_, i) => [NOW_S - (48 - i) * 3600, 0, 0, 0, 0, i < 24 ? -2 : -1, null]) }),
    indexHistory: async (name, res) => ({ index: Array.from({ length: res === '1h' ? 48 : 31 * 24 }, (_, i) => [NOW_S - (48 - i) * 3600, INDEX, INDEX, INDEX, INDEX * (1 + 0.001 * Math.sin(i))]) }),
  };
  return thalex;
}
