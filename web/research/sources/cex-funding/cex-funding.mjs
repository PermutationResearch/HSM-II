// Bybit and Binance perpetual funding history (2026-11-13). get_funding read Hyperliquid and Backpack only, so a question
// about the Bybit or Binance funding premium ended "incomplete: no tool reads bybit". Both venues publish their realized
// funding rates without a key: Bybit /v5/market/funding/history (linear USDT perps), Binance /fapi/v1/fundingRate. The
// result has get_funding's shape (current, history, mean, annualized), with each venue's own payment interval.
const BYBIT = 'https://api.bybit.com/v5/market', BINANCE = 'https://fapi.binance.com/fapi/v1';
const num = v => { const n = Number(v); return Number.isFinite(n) ? n : null; };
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
    const s = usdtPerp(symbol), span = Math.min(Math.max(Number.isInteger(days) ? days : 7, 1), 90), start = now() - span * 86_400_000;
    let rows;
    if (venue === 'bybit') {
      const body = await get(`${BYBIT}/funding/history?category=linear&symbol=${s}&startTime=${start}&endTime=${now()}&limit=200`, 'Bybit');
      if (body?.retCode !== 0) throw new Error(`Bybit: ${String(body?.retMsg ?? 'error').slice(0, 160)}`);
      rows = (body.result?.list ?? []).map(r => ({ time: Math.floor(Number(r.fundingRateTimestamp) / 1000), rate: num(r.fundingRate) }));
    } else if (venue === 'binance') {
      const body = await get(`${BINANCE}/fundingRate?symbol=${s}&startTime=${start}&limit=1000`, 'Binance');
      if (!Array.isArray(body)) throw new Error(`Binance: ${String(body?.msg ?? 'unexpected response').slice(0, 160)}`);
      rows = body.map(r => ({ time: Math.floor(Number(r.fundingTime) / 1000), rate: num(r.fundingRate) }));
    } else throw new Error('venue must be bybit or binance');
    rows = rows.filter(r => r.rate !== null && Number.isFinite(r.time)).sort((a, b) => a.time - b.time);
    if (!rows.length) throw new Error(`${venue} returned no funding for ${s} over ${span} days`);
    const gaps = rows.slice(1).map((r, i) => r.time - rows[i].time).sort((a, b) => a - b), interval = gaps.length ? Math.round(gaps[Math.floor(gaps.length / 2)] / 3600) : 8;
    const perYear = 8760 / (interval || 8), mean = rows.reduce((n, r) => n + r.rate, 0) / rows.length, annualized = Math.round(mean * perYear * 1e6) / 1e6;
    return { kind: 'perp_funding', venue, source: venue === 'bybit' ? 'Bybit public funding history (linear USDT perpetual)' : 'Binance USD-M futures public funding history',
      provider: venue === 'bybit' ? BYBIT : BINANCE, symbol: s, observed_at: Math.floor(now() / 1000), interval_hours: interval,
      current: { ...rows.at(-1), rate_pct: pct(rows.at(-1).rate) }, mean_per_payment: mean, mean_annualized: annualized, mean_annualized_pct: pct(annualized), history: rows,
      note: `Realized ${venue} funding per payment (every ${interval} h), positive when longs pay shorts. Annualized = mean rate x payments per year, no compounding. Rates are decimals; *_pct fields are percent.` };
  }
  return { funding };
}
