// Backpack perpetuals (2026-11-08): recent trades, funding history and open interest from its public REST API, no key.
const BASE = 'https://api.backpack.exchange/api/v1';
const SYMBOL = /^[A-Z0-9]{2,12}_[A-Z0-9]{2,8}(?:_PERP)?$/;
const num = v => { const n = v == null || v === '' ? NaN : Number(v); return Number.isFinite(n) ? n : null; };
// Rates are decimals per payment; the *_pct fields are the same figures in percent, so an answer can cite a percentage.
const pct = v => (v === null || v === undefined ? null : Math.round(v * 100 * 1e8) / 1e8);

/** A Backpack perp symbol, given BTC, BTC_USDC or BTC_USDC_PERP. */
export function backpackSymbol(input) {
  const raw = String(input ?? '').trim().toUpperCase();
  const s = /^[A-Z0-9]{2,12}$/.test(raw) ? `${raw}_USDC_PERP` : /_PERP$/.test(raw) ? raw : `${raw}_PERP`;
  if (!SYMBOL.test(s)) throw new Error('symbol must be a Backpack perpetual such as BTC_USDC_PERP');
  return s;
}

export function createBackpackPerps({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function get(path) {
    const response = await fetchImpl(`${BASE}${path}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(10000) });
    if (!response.ok) throw new Error(`Backpack returned HTTP ${response.status}`);
    return response.json();
  }
  async function trades({ symbol, limit = 50 } = {}) {
    const s = backpackSymbol(symbol), n = Math.min(Math.max(limit, 1), 200);
    const rows = (await get(`/trades?symbol=${s}&limit=${n}`)) || [];
    // isBuyerMaker: the seller was the aggressor.
    const out = rows.map(t => ({ time: Math.floor(Number(t.timestamp) / 1000), side: t.isBuyerMaker ? 'sell' : 'buy', price: num(t.price), size: num(t.quantity), notional: num(t.quoteQuantity) })).filter(t => t.price !== null).sort((a, b) => b.time - a.time);
    const sum = side => out.filter(t => t.side === side).reduce((x, t) => x + (t.notional ?? 0), 0), volume = out.reduce((x, t) => x + t.size, 0);
    return { kind: 'perp_trades', venue: 'backpack', source: 'Backpack public trades', symbol: s, observed_at: Math.floor(now() / 1000), trades: out,
      buy_notional: Math.round(sum('buy') * 100) / 100, sell_notional: Math.round(sum('sell') * 100) / 100, vwap: volume ? Math.round(out.reduce((x, t) => x + t.price * t.size, 0) / volume * 100) / 100 : null,
      note: 'The most recent public fills on Backpack; side is the aggressor. Not a full tape.' };
  }
  async function funding({ symbol, limit = 48 } = {}) {
    const s = backpackSymbol(symbol), rows = (await get(`/fundingRates?symbol=${s}&limit=${Math.min(Math.max(limit, 1), 500)}`)) || [];
    const history = rows.map(r => ({ time: Math.floor(Date.parse(/(?:[zZ]|[+-]\d{2}:?\d{2})$/.test(String(r.intervalEndTimestamp)) ? r.intervalEndTimestamp : `${r.intervalEndTimestamp}Z`) / 1000), rate: num(r.fundingRate) })).filter(r => r.rate !== null && Number.isFinite(r.time)).sort((a, b) => a.time - b.time);
    const gaps = history.slice(1).map((r, i) => (r.time - history[i].time) / 3600), step = gaps.length && gaps[0] > 0 && gaps.every(gap => gap === gaps[0]) ? gaps[0] : null, mean = history.length ? history.reduce((x, r) => x + r.rate, 0) / history.length : null;
    return { kind: 'perp_funding', venue: 'backpack', source: 'Backpack funding rates', symbol: s, observed_at: Math.floor(now() / 1000), current: history.length ? { ...history.at(-1), rate_pct: pct(history.at(-1).rate) } : null, interval_hours: step,
      interval_basis: step === null ? 'unavailable: fewer than two payments or nonuniform observed intervals' : 'inferred from uniform consecutive payment timestamps',
      unit: 'decimal per payment', coverage: { first_payment: history[0]?.time ?? null, last_payment: history.at(-1)?.time ?? null, payments: history.length },
      mean_annualized: mean === null || !step ? null : Math.round(mean * (8760 / step) * 1e6) / 1e6, mean_annualized_pct: mean === null || !step ? null : pct(Math.round(mean * (8760 / step) * 1e6) / 1e6), history,
      note: 'Backpack funding per interval (inferred only from uniform consecutive records; otherwise annualization is unavailable); the newest record can be the interval still running, stamped with its end. Annualized = mean rate x payments per year, no compounding. Rates are decimals; *_pct fields are the same figures in percent.' };
  }
  async function openInterest({ symbol } = {}) {
    const s = backpackSymbol(symbol), row = ((await get(`/openInterest?symbol=${s}`)) || [])[0];
    if (!row) throw new Error(`Backpack lists no open interest for ${s}`);
    return { kind: 'perp_open_interest', venue: 'backpack', source: 'Backpack open interest', symbol: s, observed_at: Math.floor(Number(row.timestamp) / 1000) || Math.floor(now() / 1000), open_interest: num(row.openInterest),
      note: 'Open interest in the base asset (one side of all open positions).' };
  }
  return { trades, funding, openInterest };
}
