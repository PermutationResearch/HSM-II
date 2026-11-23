// Nasdaq's public earnings calendar (2026-11-08), no key: the companies reporting on each date, before or after the
// session, with the consensus EPS forecast and last year's EPS. An unofficial JSON endpoint behind nasdaq.com.
const BASE = 'https://api.nasdaq.com/api/calendar/earnings';
const money = v => { const n = Number(String(v ?? '').replace(/[$,()]/g, '')); return String(v ?? '').trim() && Number.isFinite(n) ? (String(v).includes('(') ? -n : n) : null; };
const TIMES = { 'time-pre-market': 'before open', 'time-after-hours': 'after close', 'time-not-supplied': 'not given' };

export function createNasdaqCalendar({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function day(date) {
    const response = await fetchImpl(`${BASE}?date=${date}`, { headers: { accept: 'application/json', 'user-agent': 'Mozilla/5.0 research-desk' }, signal: AbortSignal.timeout(15000) });
    if (!response.ok) throw new Error(`Nasdaq calendar returned HTTP ${response.status}`);
    const body = await response.json();
    return (body.data?.rows || []).map(r => ({ date, symbol: r.symbol, name: r.name, time: TIMES[r.time] || r.time || null, market_cap: money(r.marketCap), fiscal_quarter: r.fiscalQuarterEnding || null, eps_forecast: money(r.epsForecast), estimates: Number(r.noOfEsts) || null, last_year_eps: money(r.lastYearEPS), last_year_date: r.lastYearRptDt || null }));
  }
  /** Reports over the next `days` calendar days (weekends skipped), optionally only the named symbols, largest first. */
  async function earnings({ days = 7, symbols, min_market_cap = 0, limit = 40 } = {}) {
    const span = Math.min(Math.max(Number(days) || 7, 1), 21), want = symbols?.length ? new Set(symbols.map(s => String(s).toUpperCase())) : null, rows = [], dates = [];
    for (let i = 0; i < span; i += 1) { const d = new Date(now() + i * 86400_000); if (d.getUTCDay() % 6) dates.push(d.toISOString().slice(0, 10)); }
    for (const date of dates) rows.push(...await day(date));
    const kept = rows.filter(r => (!want || want.has(r.symbol)) && (r.market_cap ?? 0) >= min_market_cap).sort((a, b) => a.date.localeCompare(b.date) || (b.market_cap ?? 0) - (a.market_cap ?? 0));
    return { kind: 'earnings_calendar', source: 'Nasdaq earnings calendar (unofficial public endpoint)', observed_at: Math.floor(now() / 1000), from: dates[0], to: dates.at(-1), total: kept.length, reports: kept.slice(0, Math.min(Math.max(limit, 1), 200)),
      note: 'Dates as Nasdaq lists them; companies move dates and Nasdaq updates late. EPS forecast is the consensus Nasdaq shows, with its estimate count.' };
  }
  return { earnings };
}
