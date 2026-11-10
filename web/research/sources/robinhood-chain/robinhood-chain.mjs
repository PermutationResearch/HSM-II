// Robinhood Chain through its official public RPC (2026-11-08), no key: ERC-20 transfers of one token over recent
// hours from eth_getLogs, and the largest current balances among the addresses those transfers touched (balanceOf).
// The RPC serves topic logs back about five weeks, at most 30,000 blocks and 10,000 logs a query, near 10 requests a
// second; blocks come about every 0.1 s. There is no holder index here: "holders" are the largest balances among
// addresses seen in the window, not the token's full holder list.
const RPC = 'https://rpc.mainnet.chain.robinhood.com';
const TRANSFER = '0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef';
const ADDRESS = /^0x[0-9a-fA-F]{40}$/;
const SPAN = 25_000;
const hex = n => '0x' + n.toString(16);
const word = a => '0x' + a.slice(2).toLowerCase().padStart(64, '0');
const addr = topic => '0x' + String(topic).slice(26).toLowerCase();

export function checkAddress(input, what = 'token') {
  const a = String(input ?? '').trim();
  if (!ADDRESS.test(a)) throw new Error(`${what} must be a 0x address`);
  return a.toLowerCase();
}

/** Decode an ABI string return (symbol, name), tolerating bytes32 tokens. */
export function decodeString(data) {
  const h = String(data || '').replace(/^0x/, '');
  if (h.length < 64) return null;
  if (h.length === 64) return Buffer.from(h, 'hex').toString('utf8').replace(/\0+$/, '') || null;
  const len = parseInt(h.slice(64, 128), 16);
  return Number.isFinite(len) && len < 200 ? Buffer.from(h.slice(128, 128 + len * 2), 'hex').toString('utf8') : null;
}

export function createRobinhoodChain({ fetchImpl = fetch, now = () => Date.now(), sleep = ms => new Promise(r => setTimeout(r, ms)), rpc = RPC } = {}) {
  let id = 0;
  async function call(method, params) {
    for (let attempt = 0; ; attempt += 1) {
      const response = await fetchImpl(rpc, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params }), signal: AbortSignal.timeout(20000) });
      if (response.status === 429 && attempt < 3) { await sleep(400 * (attempt + 1)); continue; }
      if (!response.ok) throw new Error(`Robinhood Chain RPC returned HTTP ${response.status}`);
      const body = await response.json();
      if (body.error) { const e = new Error(String(body.error.message || 'RPC error').slice(0, 200)); e.rpc = body.error; throw e; }
      return body.result;
    }
  }
  const ethCall = (to, data) => call('eth_call', [{ to, data }, 'latest']);
  async function meta(token) {
    const [dec, sym, supply] = await Promise.all([ethCall(token, '0x313ce567').catch(() => null), ethCall(token, '0x95d89b41').catch(() => null), ethCall(token, '0x18160ddd').catch(() => null)]);
    const decimals = dec && dec !== '0x' ? parseInt(dec, 16) : null;
    if (decimals === null) throw new Error(`${token} answers no ERC-20 decimals on Robinhood Chain`);
    return { decimals, symbol: decodeString(sym), total_supply: supply && supply !== '0x' ? Number(BigInt(supply)) / 10 ** decimals : null };
  }
  // A range that returns too many logs or times out is split in two, three levels deep at most.
  async function logs(token, from, to, depth = 0) {
    try { return await call('eth_getLogs', [{ address: token, topics: [TRANSFER], fromBlock: hex(from), toBlock: hex(to) }]); }
    catch (e) {
      if (depth >= 3 || to <= from || !/more than|too many|timed out|limit/i.test(e.message)) throw e;
      const mid = Math.floor((from + to) / 2);
      return [...await logs(token, from, mid, depth + 1), ...await logs(token, mid + 1, to, depth + 1)];
    }
  }
  async function window(token, hours) {
    const head = parseInt(await call('eth_blockNumber', []), 16), span = Math.round(Math.min(Math.max(Number(hours) || 1, 0.1), 24) * 3600 / 0.101), out = [];
    for (let to = head; to > head - span; to -= SPAN) { out.push(...await logs(token, Math.max(head - span + 1, to - SPAN + 1), to)); await sleep(120); }
    return { head, from_block: head - span + 1, logs: out };
  }

  async function transfers({ token, hours = 1, limit = 50 } = {}) {
    const t = checkAddress(token), m = await meta(t), w = await window(t, hours);
    const rows = w.logs.filter(l => l.topics?.length === 3).map(l => ({ block: parseInt(l.blockNumber, 16), tx: l.transactionHash, from: addr(l.topics[1]), to: addr(l.topics[2]), amount: Number(BigInt(l.data === '0x' ? 0 : l.data)) / 10 ** m.decimals }))
      .sort((a, b) => b.block - a.block);
    const zero = '0x' + '0'.repeat(40), minted = rows.filter(r => r.from === zero).reduce((n, r) => n + r.amount, 0), burned = rows.filter(r => r.to === zero).reduce((n, r) => n + r.amount, 0);
    const senders = new Set(rows.map(r => r.from)), receivers = new Set(rows.map(r => r.to));
    return { kind: 'chain_transfers', source: 'Robinhood Chain official RPC (eth_getLogs)', chain: 'robinhood', token: t, symbol: m.symbol, decimals: m.decimals, observed_at: Math.floor(now() / 1000), hours: Number(hours), head_block: w.head, from_block: w.from_block,
      count: rows.length, volume: rows.reduce((n, r) => n + r.amount, 0), minted, burned, unique_senders: senders.size, unique_receivers: receivers.size,
      largest: [...rows].sort((a, b) => b.amount - a.amount).slice(0, 10), recent: rows.slice(0, Math.min(Math.max(limit, 1), 200)),
      note: 'Every ERC-20 Transfer log of this token in the window, amounts in token units. Transfers include pool and router hops, so they are movement, not trades; a mint comes from and a burn goes to the zero address.' };
  }

  async function holders({ token, hours = 24, top = 20 } = {}) {
    const t = checkAddress(token), m = await meta(t), w = await window(t, hours), seen = new Map();
    for (const l of w.logs) if (l.topics?.length === 3) { const amount = Number(BigInt(l.data === '0x' ? 0 : l.data)); seen.set(addr(l.topics[2]), (seen.get(addr(l.topics[2])) || 0) + amount); }
    seen.delete('0x' + '0'.repeat(40));
    const candidates = [...seen.entries()].sort((a, b) => b[1] - a[1]).slice(0, 60).map(([a]) => a), balances = [];
    for (let i = 0; i < candidates.length; i += 4) {
      balances.push(...await Promise.all(candidates.slice(i, i + 4).map(async a => ({ address: a, balance: Number(BigInt(await ethCall(t, '0x70a08231' + word(a).slice(2)))) / 10 ** m.decimals }))));
      await sleep(100);
    }
    const ranked = balances.filter(b => b.balance > 0).sort((a, b) => b.balance - a.balance).slice(0, Math.min(Math.max(top, 1), 50))
      .map(b => ({ ...b, share: m.total_supply ? b.balance / m.total_supply : null }));
    return { kind: 'token_holders', source: 'Robinhood Chain official RPC (Transfer logs, balanceOf)', chain: 'robinhood', token: t, symbol: m.symbol, total_supply: m.total_supply, observed_at: Math.floor(now() / 1000), window_hours: Number(hours),
      addresses_seen: seen.size, checked: candidates.length, holders: ranked, top_share: m.total_supply ? ranked.slice(0, 10).reduce((n, b) => n + b.balance, 0) / m.total_supply : null,
      note: `Current balances of the ${candidates.length} addresses that received the most of this token in the last ${hours} h; a large holder that did not receive in the window is missing. Pools and contracts count as holders. Not a full holder list.` };
  }
  return { transfers, holders, meta };
}
