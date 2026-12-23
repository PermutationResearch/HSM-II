// OKX liquidations (2026-11-08): filled liquidation orders on OKX perpetual swaps, from its public REST API, no key.
// It is one venue's single orders, not the market's; other venues' liquidations per bar, and their history, come from
// sources/coinalyze (2026-11-21), which has none for Hyperliquid. Sizes come in contracts and are converted with OKX's own contract value.
const BASE = 'https://www.okx.com/api/v5/public';
const num = v => { const n = Number(v); return Number.isFinite(n) ? n : null; };

export function okxUnderlying(input) {
  const raw = String(input ?? '').trim().toUpperCase();
  const u = /^[A-Z0-9]{2,10}$/.test(raw) ? `${raw}-USDT` : raw;
  if (!/^[A-Z0-9]{2,10}-(USDT|USDC|USD)$/.test(u)) throw new Error('underlying must look like BTC or BTC-USDT');
  return u;
}

export function createOkxLiquidations({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  const contractValue = new Map();
  async function get(path) {
    const response = await fetchImpl(`${BASE}${path}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(10000) });
    if (!response.ok) throw new Error(`OKX returned HTTP ${response.status}`);
    const body = await response.json();
    if (body.code !== '0') throw new Error(`OKX: ${String(body.msg || body.code).slice(0, 120)}`);
    return body.data || [];
  }
  async function ctVal(instId) {
    if (contractValue.has(instId)) return contractValue.get(instId);
    const [inst] = await get(`/instruments?instType=SWAP&instId=${encodeURIComponent(instId)}`);
    const v = num(inst?.ctVal);
    if (v === null) throw new Error(`OKX lists no swap ${instId}`);
    contractValue.set(instId, v);
    return v;
  }
  async function liquidations({ underlying = 'BTC', limit = 100 } = {}) {
    const u = okxUnderlying(underlying), n = Math.min(Math.max(limit, 1), 100);
    const data = await get(`/liquidation-orders?instType=SWAP&uly=${encodeURIComponent(u)}&state=filled&limit=${n}`);
    const rows = [];
    for (const group of data) {
      const value = await ctVal(group.instId);
      for (const d of group.details || []) {
        const size = num(d.sz), price = num(d.bkPx);
        if (size === null || price === null) continue;
        rows.push({ time: Math.floor(Number(d.ts) / 1000), instrument: group.instId, position: d.posSide || (d.side === 'sell' ? 'long' : 'short'), price, size_base: Math.round(size * value * 1e8) / 1e8, notional: Math.round(size * value * price * 100) / 100 });
      }
    }
    rows.sort((a, b) => b.time - a.time);
    const total = side => Math.round(rows.filter(r => r.position === side).reduce((x, r) => x + r.notional, 0) * 100) / 100;
    return { kind: 'liquidations', venue: 'okx', source: 'OKX public liquidation orders', underlying: u, observed_at: Math.floor(now() / 1000), liquidations: rows,
      long_notional: total('long'), short_notional: total('short'), window_start: rows.at(-1)?.time ?? null,
      note: 'Filled liquidations on OKX perpetual swaps only (the most recent orders OKX returns), sized with its contract value. Longs liquidated are forced sells; shorts are forced buys.' };
  }
  return { liquidations };
}
