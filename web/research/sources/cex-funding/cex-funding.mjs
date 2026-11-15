// Bybit and Binance perpetual funding history (2026-11-13). get_funding read Hyperliquid and Backpack only, so a question
// about the Bybit or Binance funding premium ended "incomplete: no tool reads bybit". Both venues publish their realized
// funding rates without a key: Bybit /v5/market/funding/history (linear USDT perps), Binance /fapi/v1/fundingRate. The
// result has get_funding's shape (current, history, mean, annualized), with each venue's own payment interval.
const BYBIT = 'https://api.bybit.com/v5/market', BINANCE = 'https://fapi.binance.com/fapi/v1';
const num = v => { const n = v == null || v === '' ? NaN : Number(v); return Number.isFinite(n) ? n : null; };
const pct = v => (Number.isFinite(v) ? Math.round(v * 1e8) / 1e6 : null);

/** BTC, btc, BTCUSDT or BTC-PERP to the venues' linear USDT perpetual (BTCUSDT). */
export function usdtPerp(symbol) {
  const s = String(symbol ?? '').toUpperCase().replace(/[-_/]?(USDT|USD|PERP|USDC)$/g, '').replace(/[^A-Z0-9]/g, '');
  if (!/^[A-Z0-9]{1,15}$/.test(s)) throw new Error('symbol must be a coin such as BTC or ETH');
  return `${s}USDT`;
}

export function createCexFunding({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function get(url, venue) {
    const response = await fetchImpl(url, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(15000) });
    if (response.status === 451 || response.status === 403) throw new Error(`${venue} refuses requests from this region (HTTP ${response.status})`);
    if (!response.ok) throw new Error(`${venue} returned HTTP ${response.status}`);
    return response.json();
  }
  /** Realized funding over the last `days`: rows of { time (s), rate (decimal per payment) }, oldest first. */
  async function funding({ venue, symbol, days = 7 } = {}) {
    if (!['bybit', 'binance'].includes(venue)) throw new Error('venue must be bybit or binance');
    const s = usdtPerp(symbol), span = Math.min(Math.max(Number.isInteger(days) ? days : 7, 1), 90), end = now(), start = end - span * 86_400_000;
    const limit = venue === 'bybit' ? 200 : 1000, payments = new Map();
    let from = start, to = end, pages = 0;
    // Bybit supports bounded endTime pages (up to 200); Binance returns ascending
    // startTime pages (up to 1000). Both timestamps are milliseconds.
    // https://bybit-exchange.github.io/docs/v5/market/history-fund-rate
    // https://developers.binance.com/docs/derivatives/usds-margined-futures/market-data/rest-api/Get-Funding-Rate-History
    while (from <= to) {
      const url = venue === 'bybit'
        ? `${BYBIT}/funding/history?category=linear&symbol=${s}&startTime=${from}&endTime=${to}&limit=${limit}`
        : `${BINANCE}/fundingRate?symbol=${s}&startTime=${from}&endTime=${to}&limit=${limit}`;
      const body = await get(url, venue === 'bybit' ? 'Bybit' : 'Binance');
      pages += 1;
      if (venue === 'bybit' && body?.retCode !== 0) throw new Error(`Bybit: ${String(body?.retMsg ?? 'error').slice(0, 160)}`);
      const page = venue === 'bybit' ? body.result?.list : body;
      if (!Array.isArray(page)) throw new Error(`${venue}: unexpected funding history response`);
      const timestamps = [];
      for (const row of page) {
        const timestamp = num(venue === 'bybit' ? row.fundingRateTimestamp : row.fundingTime), rate = num(row.fundingRate);
        if (timestamp === null || timestamp < from || timestamp > to) continue;
        timestamps.push(timestamp);
        if (rate !== null) payments.set(timestamp, { time: Math.floor(timestamp / 1000), rate });
      }
      if (page.length < limit) break;
      if (!timestamps.length) throw new Error(`${venue} funding history pagination did not advance`);
      if (venue === 'bybit') to = Math.min(...timestamps) - 1;
      else from = Math.max(...timestamps) + 1;
    }
    const rows = [...payments.values()].sort((a, b) => a.time - b.time);
    if (!rows.length) throw new Error(`${venue} returned no funding for ${s} over ${span} days`);
    const gaps = rows.slice(1).map((r, i) => (r.time - rows[i].time) / 3600);
    const interval = gaps.length && gaps[0] > 0 && gaps.every(gap => gap === gaps[0]) ? gaps[0] : null;
    const mean = rows.reduce((n, r) => n + r.rate, 0) / rows.length;
    const annualized = interval === null ? null : Math.round(mean * (8760 / interval) * 1e6) / 1e6;
    return { kind: 'perp_funding', venue, source: venue === 'bybit' ? 'Bybit public funding history (linear USDT perpetual)' : 'Binance USD-M futures public funding history',
      provider: venue === 'bybit' ? BYBIT : BINANCE, symbol: s, observed_at: Math.floor(end / 1000), interval_hours: interval,
      interval_basis: interval === null ? 'unavailable: fewer than two payments or nonuniform observed intervals' : 'inferred from uniform consecutive payment timestamps',
      unit: 'decimal per payment', rate_type: 'realized',
      current: { ...rows.at(-1), rate_pct: pct(rows.at(-1).rate) }, mean_per_payment: mean, mean_annualized: annualized, mean_annualized_pct: pct(annualized), history: rows,
      coverage: { requested_from: Math.floor(start / 1000), requested_to: Math.floor(end / 1000), first_payment: rows[0].time, last_payment: rows.at(-1).time, payments: rows.length, pages, history_exhausted: true },
      note: `Realized ${venue} funding per payment${interval === null ? '; payment interval is not established, so annualization is unavailable' : ` (every ${interval} h, inferred from observed timestamps)`}, positive when longs pay shorts. Annualized = mean rate x payments per 365-day year, no compounding. Rates are decimals; *_pct fields are percent. Coverage reports actual payments returned, not proof that every expected payment exists.` };
  }
  return { funding };
}
