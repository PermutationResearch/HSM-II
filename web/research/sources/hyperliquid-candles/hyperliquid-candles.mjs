// Hyperliquid public candles (2026-11-08): open, high, low and close per interval for one perpetual, from the public
// info endpoint (no key). These are perpetual-contract trade prices on Hyperliquid, not cash-market FX, index or
// commodity quotes; the newest candle is usually still open. Main-dex coins are plain (BTC, ETH); HIP-3 builder
// markets carry their dex prefix (xyz:JPY is the yen perpetual, quoted in yen per dollar, so it reads as USD/JPY).
const ENDPOINT = 'https://api.hyperliquid.xyz/info';
export const HL_INTERVAL_SECONDS = Object.freeze({ '1h': 3600, '4h': 14400, '1d': 86400 });
const MAX_CANDLES = 1000;
const COIN = /^(?:[a-z]{2,10}:)?[A-Z0-9]{1,20}$/;
// Common names for the builder markets the macro board already reads.
const ALIASES = Object.freeze({ USDJPY: 'xyz:JPY', JPY: 'xyz:JPY', EURUSD: 'xyz:EUR', EUR: 'xyz:EUR', GOLD: 'xyz:GOLD', XAU: 'xyz:GOLD',
  SILVER: 'xyz:SILVER', XAG: 'xyz:SILVER', COPPER: 'xyz:COPPER', NATGAS: 'xyz:NATGAS', BRENT: 'xyz:BRENTOIL', BRENTOIL: 'xyz:BRENTOIL',
  SP500: 'xyz:SP500', SPX: 'xyz:SP500', TLT: 'xyz:TLT' });

/** The exact Hyperliquid coin for a name, or an error naming the expected form. */
export function resolveCoin(input) {
  const raw = String(input ?? '').trim();
  const alias = ALIASES[raw.toUpperCase().replace(/[^A-Z0-9]/g, '')];
  const coin = alias ?? (raw.includes(':') ? `${raw.split(':')[0].toLowerCase()}:${raw.split(':')[1].toUpperCase()}` : raw.toUpperCase());
  if (!COIN.test(coin)) throw new Error('coin must be a Hyperliquid perpetual such as BTC, ETH or xyz:JPY');
  return coin;
}

export function createHyperliquidCandles({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  return async function candles({ coin, interval = '1d', days = 365 } = {}) {
    const exact = resolveCoin(coin);
    const step = HL_INTERVAL_SECONDS[interval];
    if (!step) throw new Error(`interval must be one of ${Object.keys(HL_INTERVAL_SECONDS).join(', ')}`);
    const wanted = Number.isInteger(days) && days >= 1 ? days : 365;
    // At most 1000 candles per read, so a long range at a short interval is shortened, and the result says so.
    const span = Math.min(wanted * 86400, MAX_CANDLES * step), endTime = now(), startTime = endTime - span * 1000;
    const response = await fetchImpl(ENDPOINT, { method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ type: 'candleSnapshot', req: { coin: exact, interval, startTime, endTime } }), signal: AbortSignal.timeout(10000) });
    if (!response.ok) throw new Error(`Hyperliquid candles returned HTTP ${response.status}`);
    const body = await response.json();
    if (!Array.isArray(body)) throw new Error('Hyperliquid candles returned an unexpected shape');
    const rows = body.map(c => ({ time: Math.floor(Number(c.t) / 1000), close_time: Math.floor(Number(c.T) / 1000), open: Number(c.o), high: Number(c.h), low: Number(c.l), close: Number(c.c), volume: Number(c.v) }))
      .filter(r => [r.time, r.close_time, r.open, r.high, r.low, r.close].every(Number.isFinite) && r.low <= r.high)
      .sort((a, b) => a.time - b.time)
      .map(r => ({ ...r, open_candle: r.close_time * 1000 > endTime }));
    const shortened = span < wanted * 86400;
    // The period summary (2026-11-09, chat test): asked for the high and low, the model had to compute them and the claim
    // check held them back, since only returned figures can be cited.
    const hi = rows.reduce((b, r) => (b === null || r.high > b.high ? r : b), null), lo = rows.reduce((b, r) => (b === null || r.low < b.low ? r : b), null);
    const summary = rows.length ? { period_high: hi.high, period_high_at: new Date(hi.time * 1000).toISOString().slice(0, 10), period_low: lo.low, period_low_at: new Date(lo.time * 1000).toISOString().slice(0, 10), first_open: rows[0].open, last_close: rows.at(-1).close,
      change_pct: rows[0].open ? Math.round((rows.at(-1).close / rows[0].open - 1) * 1e6) / 1e4 : null } : {};
    return { kind: 'hyperliquid_candles', source: 'Hyperliquid public candles', coin: exact, interval, observed_at: Math.floor(endTime / 1000), ...summary, rows,
      presentation_hints: { already_displayed: 'candlestick chart of these candles with the period high and low', note: 'The chart is on screen; cite period_high, period_low, last_close and change_pct instead of drawing it again.' },
      requested_days: wanted, covered_days: Math.round(span / 86400 * 10) / 10,
      note: `Hyperliquid perpetual trade-price candles${exact.startsWith('xyz:') ? ' from a builder-deployed market' : ''}, not cash-market quotes.${rows.at(-1)?.open_candle ? ' The newest candle is still open.' : ''}${shortened ? ` Limited to the latest ${MAX_CANDLES} candles at this interval.` : ''}${rows.length && rows[0].time > startTime / 1000 + step ? ' History starts at the market\'s first candle.' : ''}` };
  };
}
