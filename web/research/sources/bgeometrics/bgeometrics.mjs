// bitcoin-data.com (BGeometrics) daily files (2026-11-19): two keyless JSON files the series catalog reads. Measured
// that day: /v1/etf-btc-total held 703 rows from 2024-01-11 (the BTC all US spot bitcoin ETFs hold, one total, trading
// days only) and /v1/open-interest-futures held 1,446 rows from 2022-11-19 (USD, a total and 14 venues). The newest
// row was one to three days old. A keyless client gets 10 requests an hour and then 429 on every path, so a file is
// kept in memory for an hour. Other paths on the site need a subscription (miner reserves answered 403).
const BASE = 'https://bitcoin-data.com/v1';
export const BGEOMETRICS_FILES = Object.freeze({
  etf_btc_total: { path: 'etf-btc-total', field: 'etfBtcTotal', unit: 'BTC', name: 'BTC held by the US spot bitcoin ETFs' },
  open_interest_futures: { path: 'open-interest-futures', field: 'openInterestFutures', unit: 'USD', name: 'Bitcoin futures open interest, all listed venues' },
});

/** Rows of one field, oldest first; a row without a date or a finite value is left out. */
export function parseBgeometrics(body, field) {
  if (!Array.isArray(body)) throw new Error('bitcoin-data.com returned an unexpected shape');
  return body.filter(r => /^\d{4}-\d{2}-\d{2}$/.test(r?.d ?? '') && r[field] !== null && r[field] !== '' && Number.isFinite(Number(r[field]))).map(r => ({ time: Date.parse(`${r.d}T00:00:00Z`) / 1000, close: Number(r[field]) })).sort((a, b) => a.time - b.time);
}

export function createBgeometrics({ fetchImpl = fetch, now = () => Date.now(), ttlMs = 60 * 60_000 } = {}) {
  const kept = new Map();
  async function daily({ series, days = 365 } = {}) {
    const file = BGEOMETRICS_FILES[series];
    if (!file) throw new Error(`series must be one of ${Object.keys(BGEOMETRICS_FILES).join(', ')}`);
    let hit = kept.get(series);
    if (!hit || now() - hit.at > ttlMs) {
      const response = await fetchImpl(`${BASE}/${file.path}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(30000) });
      if (response.status === 429) throw new Error('bitcoin-data.com allows a keyless client 10 requests an hour and that is used up; try again within the hour');
      if (!response.ok) throw new Error(`bitcoin-data.com returned HTTP ${response.status} for ${file.path}`);
      hit = { at: now(), rows: parseBgeometrics(await response.json(), file.field) };
      kept.set(series, hit);
    }
    const from = Math.floor(now() / 1000) - Math.min(Math.max(Math.floor(days), 1), 36500) * 86400;
    return { kind: 'price_series', source: 'bitcoin-data.com (BGeometrics)', venue: 'bgeometrics', symbol: series, name: file.name, interval: '1d', unit: file.unit, observed_at: Math.floor(hit.at / 1000), rows: hit.rows.filter(r => r.time >= from) };
  }
  return { daily };
}
