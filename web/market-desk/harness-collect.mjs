// Collectors for the paper-trading harness. Each returns point-in-time observations for harness-store.mjs.
// Network access is injected (fetchImpl, rpc) so tests run offline. Quotes reuse the official-identity gate in
// stock-quotes.mjs: a price joins a token only through an exact Robinhood directory match.
import { keccak_256 } from '@noble/hashes/sha3.js';
import { parseOfficialAssets } from './official-stocks.mjs';
import { createStockQuoteClient } from './stock-quotes.mjs';
import { poolReserves, USDG } from './harness-market.mjs';

export const V4_POOL_MANAGER = '0x8366a39cc670b4001a1121b8f6a443a643e40951';
const SEL = { slot0: '0x3850c7bd', liquidity: '0x1a686502', fee: '0xddca3f43', extsload: '0x1e2eaeaf', oraclePaused: '0x7706ba52' };
const UA = { Accept: 'application/json', 'User-Agent': 'RobinhoodTrenchesHarness/1.0' };
const word = (hex, i) => BigInt('0x' + hex.slice(2 + 64 * i, 66 + 64 * i));
const hex32 = n => n.toString(16).padStart(64, '0');

export async function fetchJson(fetchImpl, url, { timeoutMs = 20_000, headers = UA, maxBytes = 8_000_000 } = {}) {
  const response = await fetchImpl(url, { headers, redirect: 'follow', signal: AbortSignal.timeout(timeoutMs) });
  if (!response.ok) throw new Error(`HTTP ${response.status} ${url}`);
  const text = await response.text();
  if (text.length > maxBytes) throw new Error(`Response too large ${url}`);
  return JSON.parse(text);
}

/** JSON-RPC batch over HTTP; returns results in call order (null for errors). */
export function httpRpc(url, fetchImpl = (...a) => fetch(...a)) {
  return async calls => {
    const body = calls.map((c, id) => ({ jsonrpc: '2.0', id, method: c.method, params: c.params }));
    const response = await fetchImpl(url, { method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body), signal: AbortSignal.timeout(20_000) });
    if (!response.ok) throw new Error(`RPC HTTP ${response.status}`);
    const out = await response.json();
    if (!Array.isArray(out)) throw new Error(`RPC batch rejected: ${JSON.stringify(out).slice(0, 200)}`);
    const byId = new Map(out.map(x => [x.id, x.result ?? null]));
    return calls.map((_, id) => byId.get(id) ?? null);
  };
}

/** Official directory: Map(address -> issuer) exactly as the server's identity gate builds it. */
export async function collectCatalog({ fetchImpl, now, source }) {
  const body = await fetchJson(fetchImpl, source);
  return parseOfficialAssets(body, { fetchedAt: Math.floor(now()) });
}

/** Robinhood quotes for `symbols` (token units via currentMultiplier), identity-gated by the official catalog. */
export async function collectQuotes({ fetchImpl, now, catalog, symbols }) {
  const wanted = new Set(symbols);
  const issuers = [...catalog.values()].filter(i => wanted.has(i.symbol));
  const client = createStockQuoteClient({ issuers: () => issuers, fetchImpl, now, refreshSeconds: 0 });
  await client.refresh();
  const fetchedAt = now(), out = [];
  for (const issuer of issuers) {
    const q = client.get(issuer.address);
    if (q.generated_at === null) continue;
    out.push({ source: 'robinhood/rhj/prices', kind: 'quote', key: issuer.symbol, observed_at: q.generated_at, fetched_at: fetchedAt,
      max_age_s: 120, value: { token: issuer.address, status: q.status, halted: q.is_trading_halt,
        bid: q.token_bid_usd, ask: q.token_ask_usd, mid: q.token_mid_usd, underlying_mid: q.last_underlying_mid_usd,
        multiplier: q.current_multiplier, conversion_status: q.token_conversion_status ?? null,
        pending_multiplier: issuer.pending_multiplier || null, asset_status: issuer.asset_status } });
  }
  return out;
}

const v4StateSlot = poolId => BigInt('0x' + Buffer.from(keccak_256(Buffer.from(poolId.slice(2) + hex32(6n), 'hex'))).toString('hex'));

/** On-chain pool state (latest block) plus the token's advisory oraclePaused() flag. */
export async function collectPools({ rpc, pools, now, unknownHookFeeBps = 30 }) {
  const calls = [{ method: 'eth_getBlockByNumber', params: ['latest', false] }];
  for (const p of pools) {
    if (p.venue === 'v3') {
      calls.push({ method: 'eth_call', params: [{ to: p.pool, data: SEL.slot0 }, 'latest'] },
        { method: 'eth_call', params: [{ to: p.pool, data: SEL.liquidity }, 'latest'] },
        { method: 'eth_call', params: [{ to: p.pool, data: SEL.fee }, 'latest'] });
    } else {
      const slot = v4StateSlot(p.pool);
      calls.push({ method: 'eth_call', params: [{ to: V4_POOL_MANAGER, data: SEL.extsload + hex32(slot) }, 'latest'] },
        { method: 'eth_call', params: [{ to: V4_POOL_MANAGER, data: SEL.extsload + hex32(slot + 3n) }, 'latest'] },
        null);
    }
    calls.push({ method: 'eth_call', params: [{ to: p.token, data: SEL.oraclePaused }, 'latest'] });
  }
  const live = calls.filter(Boolean);
  const results = await rpc(live);
  const byCall = new Map(live.map((c, i) => [c, results[i]]));
  const block = byCall.get(calls[0]);
  const blockTs = block?.timestamp ? Number(BigInt(block.timestamp)) : null;
  const fetchedAt = now(), observedAt = blockTs && blockTs <= fetchedAt + 60 ? blockTs : fetchedAt;
  const out = [];
  pools.forEach((p, i) => {
    const [a, b, c, d] = calls.slice(1 + i * 4, 5 + i * 4).map(x => (x ? byCall.get(x) : null));
    if (!a || a === '0x' || !b || b === '0x') return;
    const slot0 = word(a, 0);
    const sqrtPriceX96 = slot0 & ((1n << 160n) - 1n);
    const liquidity = p.venue === 'v3' ? word(b, 0) : word(b, 0) & ((1n << 128n) - 1n);
    let feeBps, feeSource;
    if (p.venue === 'v3') { feeBps = c && c !== '0x' ? Number(word(c, 0)) / 100 : null; feeSource = 'onchain:fee()'; }
    else {
      const lpFee = Number((slot0 >> 208n) & 0xffffffn);
      if (lpFee > 0) { feeBps = lpFee / 100; feeSource = 'onchain:slot0.lpFee'; }
      else { feeBps = unknownHookFeeBps; feeSource = 'assumed:hook-fee (slot0.lpFee = 0)'; }
    }
    const reserves = poolReserves({ sqrtPriceX96, liquidity, token: p.token });
    if (!reserves || feeBps === null) return;
    out.push({ source: 'robinhood-chain/eth_call', kind: 'pool', key: p.symbol, observed_at: observedAt, fetched_at: fetchedAt,
      max_age_s: 120, value: { pool: p.pool, venue: p.venue, token: p.token, sqrt_price_x96: sqrtPriceX96.toString(),
        liquidity: liquidity.toString(), fee_bps: feeBps, fee_source: feeSource, mid: reserves.mid,
        token_reserve: reserves.tokenReserve, usd_reserve: reserves.usdReserve,
        oracle_paused: d && d !== '0x' ? word(d, 0) !== 0n : null, block_number: block?.number ? Number(BigInt(block.number)) : null } });
  });
  return out;
}

/** Yahoo chart bars (unofficial endpoint): one observation per completed 15-minute bar close. */
export async function collectFutures({ fetchImpl, now, symbols, base }) {
  const out = [];
  for (const symbol of symbols) {
    const body = await fetchJson(fetchImpl, `${base}${encodeURIComponent(symbol)}?interval=15m&range=5d&includePrePost=true`,
      { headers: { 'User-Agent': 'Mozilla/5.0' } });
    const r = body?.chart?.result?.[0];
    if (!r?.timestamp) continue;
    const closes = r.indicators.quote[0].close, fetchedAt = now();
    r.timestamp.forEach((t, i) => {
      const end = t + 900;
      if (closes[i] == null || end > fetchedAt) return;
      out.push({ source: 'yahoo/chart(unofficial)', kind: 'futures', key: symbol, observed_at: end, fetched_at: fetchedAt,
        max_age_s: 1800, value: { close: closes[i], bar_start: t } });
    });
  }
  return out;
}

/** 6-1 and 12-1 month momentum, 200-day trend and 60-day volatility from daily closes (oldest first). */
export function momentumFromCloses(closes) {
  const c = closes.filter(x => Number.isFinite(x) && x > 0);
  if (c.length < 253) return null;
  const last = c.at(-1), ma200 = c.slice(-200).reduce((a, b) => a + b, 0) / 200;
  const rets = c.slice(-61).map((x, i, a) => (i ? Math.log(x / a[i - 1]) : null)).slice(1);
  const mean = rets.reduce((a, b) => a + b, 0) / rets.length;
  const vol = Math.sqrt(rets.reduce((a, x) => a + (x - mean) ** 2, 0) / (rets.length - 1)) * Math.sqrt(252) * 100;
  return { m6_1_pct: (c.at(-22) / c.at(-127) - 1) * 100, m12_1_pct: (c.at(-22) / c.at(-253) - 1) * 100,
    above_ma200: last > ma200, vol_pct: vol, last_close: last };
}

/** Daily momentum per symbol from Yahoo adjusted closes. Paced to stay polite; failures are reported, not hidden. */
export async function collectMomentum({ fetchImpl, now, symbols, base, paceMs = 1200, sleep = ms => new Promise(r => setTimeout(r, ms)) }) {
  const out = [], failed = [];
  for (const symbol of symbols) {
    try {
      const body = await fetchJson(fetchImpl, `${base}${encodeURIComponent(symbol)}?interval=1d&range=2y`, { headers: { 'User-Agent': 'Mozilla/5.0' } });
      const r = body?.chart?.result?.[0];
      const closes = r?.indicators?.adjclose?.[0]?.adjclose ?? [];
      const m = momentumFromCloses(closes);
      if (!m) { failed.push(`${symbol}: fewer than 253 daily closes`); continue; }
      const lastTs = r.timestamp.at(-1), fetchedAt = now();
      out.push({ source: 'yahoo/chart(unofficial)', kind: 'momentum', key: symbol, observed_at: Math.min(lastTs, fetchedAt), fetched_at: fetchedAt,
        max_age_s: 4 * 86_400, value: { ...m, bar_ts: lastTs } });
    } catch (failure) { failed.push(`${symbol}: ${failure.message}`); }
    if (paceMs) await sleep(paceMs);
  }
  return { observations: out, failed };
}

/** Thelma Finance public model targets (daily). GOOG maps to the GOOGL token. */
export async function collectThelma({ fetchImpl, now, source }) {
  const body = await fetchJson(fetchImpl, source);
  const builtAt = Date.parse(body?.freshness?.built_at ?? body?.model_targets?.as_of) / 1000;
  const rows = body?.model_targets?.rows;
  if (!Number.isFinite(builtAt) || !Array.isArray(rows)) throw new Error('Unexpected Thelma model-targets shape');
  const fetchedAt = now();
  return rows.map(r => ({ source: 'thelmafinance.com/data/model-targets.json', kind: 'thelma', key: r.symbol === 'GOOG' ? 'GOOGL' : r.symbol,
    observed_at: Math.min(builtAt, fetchedAt), fetched_at: fetchedAt, max_age_s: 36 * 3600,
    value: { verdict: r.verdict, sizing_verdict: r.sizing_verdict, expected_return_pct: r.expected_return_pct,
      constraints: r.constraints ?? [], as_of: body.as_of ?? null } }));
}

/** Best USDG pool for a token from GeckoTerminal (reserve-ranked). Venue from id length: 20-byte v3, 32-byte v4. */
export async function discoverUsdgPool({ fetchImpl, token }) {
  const body = await fetchJson(fetchImpl, `https://api.geckoterminal.com/api/v2/networks/robinhood/tokens/${token}/pools?page=1`,
    { headers: { Accept: 'application/json', 'User-Agent': 'curl/8.7.1' } });
  const idOf = rel => String(rel?.data?.id ?? '').split('_').pop().toLowerCase();
  const candidates = (body?.data ?? []).map(p => ({ id: String(p.attributes?.address ?? '').toLowerCase(),
    reserve: Number(p.attributes?.reserve_in_usd ?? 0), base: idOf(p.relationships?.base_token), quote: idOf(p.relationships?.quote_token) }))
    .filter(p => [p.base, p.quote].includes(USDG) && [p.base, p.quote].includes(token.toLowerCase()) && /^0x([0-9a-f]{40}|[0-9a-f]{64})$/.test(p.id))
    .sort((a, b) => b.reserve - a.reserve);
  const best = candidates[0];
  return best ? { pool: best.id, venue: best.id.length === 42 ? 'v3' : 'v4', token: token.toLowerCase(), reserve_usd: best.reserve } : null;
}

/** Save only fully priced, observed 15-minute flow after the live board has warmed up.
 * Values are sampled-chain estimates, not verified purchases or complete market flow. */
export async function collectStockFlow({ fetchImpl, now, source, pools }) {
  const body = await fetchJson(fetchImpl, source, { timeoutMs: 2000 });
  const fetched = now(), observed = body?.generated_at, since = body?.window?.collecting_since;
  if (body?.schema !== 'stock-flow/v1' || body.chain_id !== 4663 || !Number.isFinite(observed) || !Number.isFinite(since)
      || observed > fetched || fetched - observed > 120 || observed - since < 900 || !Array.isArray(body.stocks)) return [];
  const tokens = new Map(pools.map(p => [String(p.token).toLowerCase(), p.symbol]));
  return body.stocks.flatMap(row => {
    const key = tokens.get(String(row.token).toLowerCase()), flow = row.live?.m15;
    if (!key || row.symbol !== key || !flow || !Number.isFinite(flow.in_usd) || !Number.isFinite(flow.out_usd)
        || !Number.isInteger(flow.legs) || flow.legs < 1 || flow.unpriced !== 0) return [];
    return [{ source: 'market-desk/stocks/flow', kind: 'stock_flow_15m', key, observed_at: observed, fetched_at: fetched, max_age_s: 120,
      value: { token: row.token, in_usd: flow.in_usd, out_usd: flow.out_usd, net_usd: flow.in_usd - flow.out_usd,
        legs: flow.legs, collecting_since: since, basis: 'estimated observed swap legs; sampled chain, not verified purchases' } }];
  });
}
