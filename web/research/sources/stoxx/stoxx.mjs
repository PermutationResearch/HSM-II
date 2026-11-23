// STOXX index history files (2026-11-18): the VSTOXX volatility index (V2TX) from STOXX's own published history
// file, no key. Measured on 2026-11-18: "Date;Symbol;Indexvalue" with DD.MM.YYYY dates, one value a trading day from
// 04.01.1999, and the file fetched at 19:00 UTC already held that day's value. The same folder's EURO STOXX 50 file
// (h_sx5e.txt) answered 403 that day, so the index level is not read from here.
import { createHash } from 'node:crypto';

const BASE = 'https://www.stoxx.com/document/Indices/Current/HistoricalData';
export const STOXX_FILES = Object.freeze({ V2TX: { file: 'h_v2tx.txt', name: 'VSTOXX (EURO STOXX 50 volatility index)' } });

/** Rows from a STOXX history file for one symbol; lines for other symbols and the header are ignored. */
export function parseStoxxHistory(text, symbol) {
  const rows = [];
  for (const line of String(text).split(/\r?\n/)) {
    const m = /^(\d{2})\.(\d{2})\.(\d{4});([A-Z0-9]+);(-?\d+(?:\.\d+)?)\s*$/.exec(line.trim());
    if (m && m[4] === symbol) rows.push({ time: Date.UTC(Number(m[3]), Number(m[2]) - 1, Number(m[1])) / 1000, close: Number(m[5]) });
  }
  return rows.sort((a, b) => a.time - b.time);
}

export function createStoxx({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function series({ symbol = 'V2TX', days = 365 } = {}) {
    const s = String(symbol).trim().toUpperCase(), known = STOXX_FILES[s];
    if (!known) throw new Error(`symbol must be one of ${Object.keys(STOXX_FILES).join(', ')}`);
    const response = await fetchImpl(`${BASE}/${known.file}`, { headers: { accept: 'text/plain', 'user-agent': 'Mozilla/5.0 research-desk' }, signal: AbortSignal.timeout(20000) });
    if (!response.ok) throw new Error(`STOXX returned HTTP ${response.status} for ${s}`);
    const text = await response.text(), all = parseStoxxHistory(text, s);
    if (!all.length) throw new Error(`STOXX history file for ${s} held no rows`);
    const from = Math.floor(now() / 1000) - Math.min(Math.max(days, 1), 36500) * 86400;
    return { kind: 'price_series', source: 'STOXX Ltd. index history file', venue: 'stoxx', symbol: s, name: known.name, interval: '1d', unit: 'index points', observed_at: Math.floor(now() / 1000),
      payload_sha256: createHash('sha256').update(text).digest('hex'), rows: all.filter(r => r.time >= from),
      note: 'One index value a trading day as STOXX publishes it in its history file. STOXX index data is licensed; this is read for personal research.' };
  }
  return { series };
}
