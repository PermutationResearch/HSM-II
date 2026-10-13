// Records Robinhood primary quote vs on-chain DEX mid vs Chainlink, once a minute, across the
// 4pm close / post-market / 8pm overnight transitions. Read-only: public quote API + eth_call at latest.
// Usage: node gap-recorder.mjs <out.jsonl> <end ISO time>
import { appendFileSync } from 'node:fs';
import { keccak_256 } from '../../node_modules/@noble/hashes/sha3.js';

const [OUT, END] = process.argv.slice(2);
const endAt = Date.parse(END);
const RPC = 'https://robinhood-rpc.publicnode.com';
const USDG = '0x5fc5360d0400a0fd4f2af552add042d716f1d168';
const POOL_MANAGER = '0x8366a39cc670b4001a1121b8f6a443a643e40951';
const UA = { 'User-Agent': 'RobinhoodTrenchesLocal/1.0', Accept: 'application/json' };
// Dominant USDG-quoted pools observed by the local indexer on 2026-09-23 (see /api/verify/<token>.pools).
const POOLS = [
  { sym: 'NVDA', token: '0xd0601ce157db5bdc3162bbac2a2c8af5320d9eec', venue: 'v3', pool: '0xd4eb21209c4d6093f80b5b84f5c45cc093ea14a3' },
  { sym: 'PLTR', token: '0x894e1ec2d74ffe5aef8dc8a9e84686accb964f2a', venue: 'v3', pool: '0x851680416a4f4e1c463d45171d61acddbc8554c0' },
  { sym: 'META', token: '0xc0d6457c16cc70d6790dd43521c899c87ce02f35', venue: 'v4', pool: '0x5875d407a42965b0e768c8925cea290e06fa50603ef34fc99eb92a1050e6ae36' },
  { sym: 'USO', token: '0xa30fa36db767ad9ed3f7a60fc79526fb4d56d344', venue: 'v4', pool: '0x1f2ad5a274a776d8e1408292bde1d92d8fa7b6444acf14ad60b9c3e4e5b66420' },
  { sym: 'AMZN', token: '0x12f190a9f9d7d37a250758b26824b97ce941bf54', venue: 'v4', pool: '0x5619cb8420678b47997f20925eb01be8750c907d6226a0df5d7eafeff966346f' },
];
const FEEDS = { NVDA: '0x379EC4f7C378F34a1B47E4F3cbeBCbAC3E8E9F15', PLTR: '0x820ABedFF239034956B7A9d2F0a331f9F075eB4c',
  META: '0x7C38C00C30BEe9378381E7B6135d7283356D71b1', USO: '0x75a9c76Ef439e2C7c2E5a34Ab105EcFe3766431c', AMZN: '0xD5a1508ceD74c084eBf3cBe853e2C968fB2a651C' };
// v3 fee() read once at startup (0xddca3f43); v4 lpFee comes from slot0 bits 208..231 each sample.
const V3_FEES = { NVDA: 500, PLTR: 3000 };

const hex = b => Buffer.from(b).toString('hex');
// v4 StateLibrary: pools mapping lives at slot 6; slot0 = keccak256(poolId . uint256(6)).
const v4Slot0Key = id => '0x' + hex(keccak_256(Buffer.from(id.slice(2) + '6'.padStart(64, '0'), 'hex')));

function session(d) {
  const et = new Date(d.toLocaleString('en-US', { timeZone: 'America/New_York' }));
  const day = et.getDay(), m = et.getHours() * 60 + et.getMinutes();
  if ((day === 5 && m >= 1200) || day === 6 || (day === 0 && m < 1200)) return 'weekend-closed';
  if (m >= 570 && m < 960) return 'regular';
  if (m >= 960 && m < 1200) return 'post';
  if (m >= 240 && m < 570) return 'pre';
  return 'overnight';
}

async function rpcBatch(calls) {
  const body = calls.map((c, id) => ({ jsonrpc: '2.0', id, method: 'eth_call', params: [c, 'latest'] }));
  const r = await fetch(RPC, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body), signal: AbortSignal.timeout(15000) });
  const out = await r.json();
  return Object.fromEntries(out.map(x => [x.id, x.result ?? null]));
}

// USDG (6 dp) per stock token (18 dp) from sqrtPriceX96; currency0 is the lower address.
function usdgPerToken(sqrtHex, token) {
  const sqrt = BigInt(sqrtHex);
  if (sqrt === 0n) return null;
  const raw = Number(sqrt * sqrt * 10n ** 18n / (1n << 192n)) / 1e18; // token1 raw per token0 raw
  return BigInt(token) < BigInt(USDG) ? raw * 1e12 : 1e12 / raw;
}

let multipliers = {}, multipliersAt = 0;
async function refreshMultipliers() {
  const r = await fetch('https://api.robinhood.com/rhj/assets', { headers: UA, signal: AbortSignal.timeout(15000) });
  const { assets } = await r.json();
  for (const a of assets) multipliers[a.tokenSymbol] = { cur: Number(a.currentMultiplier), pending: a.pendingMultiplier || null };
  multipliersAt = Date.now();
}

async function sample() {
  if (Date.now() - multipliersAt > 30 * 60e3) await refreshMultipliers();
  const qr = await fetch('https://api.robinhood.com/rhj/prices', { headers: UA, signal: AbortSignal.timeout(15000) });
  const quotes = qr.ok ? (await qr.json()).quotes : [];
  const calls = POOLS.map(p => p.venue === 'v3'
    ? { to: p.pool, data: '0x3850c7bd' }
    : { to: POOL_MANAGER, data: '0x1e2eaeaf' + v4Slot0Key(p.pool).slice(2) });
  const feedSyms = Object.keys(FEEDS);
  for (const s of feedSyms) calls.push({ to: FEEDS[s], data: '0xfeaf968c' });
  const res = await rpcBatch(calls);
  const now = new Date();
  const lines = [];
  POOLS.forEach((p, i) => {
    const q = quotes.find(x => x.tokenSymbol === p.sym);
    const word = res[i] ? '0x' + res[i].slice(2, 66) : null;
    const sqrtHex = word ? '0x' + (BigInt(word) & ((1n << 160n) - 1n)).toString(16) : null;
    const dex = sqrtHex ? usdgPerToken(sqrtHex, p.token) : null;
    const feePips = p.venue === 'v3' ? V3_FEES[p.sym] : word ? Number((BigInt(word) >> 208n) & 0xffffffn) : null;
    const m = multipliers[p.sym]?.cur ?? null;
    const bid = q ? Number(q.bid) * m : null, ask = q ? Number(q.ask) * m : null, mid = q ? (bid + ask) / 2 : null;
    const fi = feedSyms.indexOf(p.sym);
    let cl = null, clUpdated = null;
    if (fi >= 0 && res[POOLS.length + fi]) {
      const w = res[POOLS.length + fi].slice(2);
      cl = Number(BigInt.asIntN(256, BigInt('0x' + w.slice(64, 128)))) / 1e8;
      clUpdated = Number(BigInt('0x' + w.slice(192, 256)));
    }
    lines.push({ ts: now.toISOString(), session: session(now), sym: p.sym, quote_bid: bid, quote_ask: ask, quote_mid: mid,
      quote_generated_at: q?.generatedAt ?? null, halted: q?.isTradingHalt ?? null, mint_burn_usd_day: q ? Number(q.mintBurnUsdVolume) : null,
      multiplier: m, pending_multiplier: multipliers[p.sym]?.pending ?? null,
      dex_mid: dex, pool_fee_bps: feePips == null ? null : feePips / 100, gap_bps: dex && mid ? (dex / mid - 1) * 1e4 : null,
      outside_quote: dex && bid ? (dex > ask ? 'above_ask' : dex < bid ? 'below_bid' : 'inside') : null,
      chainlink: cl, chainlink_age_s: clUpdated ? Math.round(now / 1000 - clUpdated) : null });
  });
  appendFileSync(OUT, lines.map(l => JSON.stringify(l)).join('\n') + '\n');
  return lines;
}

let failures = 0;
while (Date.now() < endAt) {
  const started = Date.now();
  try {
    const lines = await sample();
    failures = 0;
    const d = new Date();
    if (d.getMinutes() % 30 === 0) console.log(`${d.toISOString()} ${lines.map(l => `${l.sym} ${l.gap_bps?.toFixed(0)}bps`).join(' ')}`);
  } catch (e) {
    failures += 1;
    console.log(`${new Date().toISOString()} sample failed (${failures}): ${e.message}`);
    if (failures >= 20) { console.log('aborting after 20 consecutive failures'); process.exit(1); }
  }
  await new Promise(r => setTimeout(r, Math.max(1000, 60e3 - (Date.now() - started))));
}
console.log('recorder finished', new Date().toISOString());
