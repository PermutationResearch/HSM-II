// Deutsche Bundesbank time series (2026-11-18): the daily yields of the current (on-the-run) German Federal
// securities, read as CSV from the Bundesbank's statistics API with no key. Measured on 2026-11-18: the 10-year series
// starts 2001-10-01 and the two-year series 2014-01-02; a day with no fixing is a "." row, which is skipped; the file
// fetched at 19:00 UTC already held that day's value and said "last update 2026-11-18 12:31:26" (no time zone given).
import { createHash } from 'node:crypto';

const BASE = 'https://api.statistiken.bundesbank.de/rest/download';
export const BUNDESBANK_SERIES = Object.freeze({
  DE10Y: { key: 'BBSSY/D.REN.EUR.A630.000000WT1010.A', name: 'Germany: daily yield of the current 10-year Federal bond' },
  DE2Y: { key: 'BBSSY/D.REN.EUR.A610.000000WT0202.A', name: 'Germany: daily yield of the current two-year Federal Treasury notes' },
});

/** The Bundesbank CSV download: a few "label,value," header lines, then "YYYY-MM-DD,value,flag" rows. */
export function parseBundesbankCsv(text) {
  const lines = String(text).split(/\r?\n/), header = name => lines.find(l => l.toLowerCase().startsWith(`${name},`))?.split(',')[1]?.trim() ?? null;
  const rows = [];
  for (const line of lines) {
    const m = /^(\d{4}-\d{2}-\d{2}),(-?\d+(?:\.\d+)?),/.exec(line);
    if (m) rows.push({ time: Date.parse(`${m[1]}T00:00:00Z`) / 1000, close: Number(m[2]) });
  }
  return { title: lines[1]?.split(',')[1]?.trim() ?? null, unit: header('unit'), last_update: header('last update'), rows };
}

export function createBundesbank({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function series({ id = 'DE10Y', days = 365 } = {}) {
    const s = String(id).trim().toUpperCase(), known = BUNDESBANK_SERIES[s];
    if (!known) throw new Error(`id must be one of ${Object.keys(BUNDESBANK_SERIES).join(', ')}`);
    const from = new Date(now() - Math.min(Math.max(days, 1), 36500) * 86400_000).toISOString().slice(0, 10);
    const response = await fetchImpl(`${BASE}/${known.key}?format=csv&lang=en&startPeriod=${from}`, { headers: { accept: 'text/csv' }, signal: AbortSignal.timeout(20000) });
    if (!response.ok) throw new Error(`Bundesbank returned HTTP ${response.status} for ${s}`);
    const text = await response.text(), parsed = parseBundesbankCsv(text);
    if (parsed.unit !== 'PROZENT') throw new Error(`Bundesbank ${s}: expected a percent series, got unit ${parsed.unit}`);
    return { kind: 'price_series', source: 'Deutsche Bundesbank time series database', venue: 'bundesbank', symbol: s, name: known.name, interval: '1d', unit: 'percent per annum', observed_at: Math.floor(now() / 1000),
      provider_updated: parsed.last_update, payload_sha256: createHash('sha256').update(text).digest('hex'), rows: parsed.rows,
      note: `Bundesbank series ${known.key.split('/')[1]}: the yield of the bond that is the current issue on each day, so the bond changes at each new issue. Days with no fixing are skipped.` };
  }
  return { series };
}
