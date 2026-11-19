// FRED (St. Louis Fed) series through its public CSV download (2026-11-08), no key: Treasury yields (DGS10, DGS2),
// the effective fed funds rate (DFF), CPI (CPIAUCSL) and any other FRED id. Values are as FRED holds them today;
// FRED revises some series, so a past value here is not what was known on that day. Units, publication timing and
// revision behaviour for the ids named here are in series/catalog.mjs; an id named here is always read as a rate.
const CSV = 'https://fred.stlouisfed.org/graph/fredgraph.csv';
const ID = /^[A-Z0-9_]{1,30}$/;
export const FRED_NAMES = Object.freeze({ DGS10: '10-year Treasury yield', DGS2: '2-year Treasury yield', DGS3MO: '3-month Treasury yield', DFF: 'Effective fed funds rate', CPIAUCSL: 'CPI, all urban consumers', UNRATE: 'Unemployment rate', T10Y2Y: '10y minus 2y Treasury spread', VIXCLS: 'CBOE VIX close', DTWEXBGS: 'Broad trade-weighted US dollar index',
  DGS5: '5-year Treasury yield', DGS30: '30-year Treasury yield', DCOILWTICO: 'WTI crude oil spot price, Cushing' });

export function createFred({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function series({ id = 'DGS10', days = 365 } = {}) {
    const s = String(id).trim().toUpperCase();
    if (!ID.test(s)) throw new Error('id must be a FRED series id such as DGS10');
    const from = new Date(now() - Math.min(Math.max(days, 1), 36500) * 86400_000).toISOString().slice(0, 10);
    const response = await fetchImpl(`${CSV}?id=${s}&cosd=${from}`, { headers: { accept: 'text/csv' }, signal: AbortSignal.timeout(15000) });
    if (!response.ok) throw new Error(`FRED returned HTTP ${response.status} for ${s}`);
    const text = await response.text(), lines = text.trim().split(/\r?\n/);
    if (!/^(observation_date|DATE),/i.test(lines[0] || '')) throw new Error(`FRED has no series ${s}`);
    const rows = lines.slice(1).map(l => l.split(',')).map(([date, v]) => ({ time: Math.floor(Date.parse(`${date}T00:00:00Z`) / 1000), close: v === '' || v === '.' ? null : Number(v) })).filter(r => Number.isFinite(r.time) && Number.isFinite(r.close));
    return { kind: 'price_series', source: 'FRED, Federal Reserve Bank of St. Louis', venue: 'fred', symbol: s, name: FRED_NAMES[s] ?? null, interval: '1d', observed_at: Math.floor(now() / 1000), rows,
      note: 'FRED values as published today, dated by observation; holidays and unreleased days are skipped. Revised series are not point-in-time.' };
  }
  return { series };
}
