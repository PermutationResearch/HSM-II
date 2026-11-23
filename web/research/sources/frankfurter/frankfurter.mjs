// ECB reference FX rates through the Frankfurter API (2026-11-08), no key: one rate per TARGET business day, set
// around 16:00 CET. Reference rates, not tradable quotes.
const BASE = 'https://api.frankfurter.app';
const CCY = /^[A-Z]{3}$/;
const day = ms => new Date(ms).toISOString().slice(0, 10);

/** USD/JPY, USDJPY or JPY (against USD) as [base, quote]. */
export function fxPair(input) {
  const raw = String(input ?? '').trim().toUpperCase().replace(/[-/ ]/g, '');
  const pair = raw.length === 3 ? ['USD', raw] : [raw.slice(0, 3), raw.slice(3)];
  if (!CCY.test(pair[0]) || !CCY.test(pair[1]) || pair[0] === pair[1]) throw new Error('pair must look like USD/JPY or EURUSD');
  return pair;
}

export function createFrankfurter({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function rates({ pair = 'USD/JPY', days = 365 } = {}) {
    const [base, quote] = fxPair(pair), span = Math.min(Math.max(days, 1), 3650);
    const response = await fetchImpl(`${BASE}/${day(now() - span * 86400_000)}..${day(now())}?from=${base}&to=${quote}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(10000) });
    if (response.status === 404) throw new Error(`The ECB publishes no reference rate for ${base}/${quote}`);
    if (!response.ok) throw new Error(`Frankfurter returned HTTP ${response.status}`);
    const body = await response.json();
    const rows = Object.entries(body.rates || {}).map(([date, r]) => ({ time: Math.floor(Date.parse(`${date}T15:00:00Z`) / 1000), close: Number(r[quote]) })).filter(r => Number.isFinite(r.close)).sort((a, b) => a.time - b.time);
    return { kind: 'price_series', source: 'ECB reference rates (Frankfurter)', venue: 'ecb', symbol: `${base}/${quote}`, interval: '1d', observed_at: Math.floor(now() / 1000), rows,
      note: 'ECB euro reference rates, crossed for non-euro pairs; one fixing per business day, not a tradable quote.' };
  }
  return { rates };
}
