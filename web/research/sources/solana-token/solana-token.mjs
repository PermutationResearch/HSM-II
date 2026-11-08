// A Solana SPL token from the public mainnet RPC (2026-11-08), no key: mint supply, decimals, and whether a mint or
// freeze authority remains, plus the largest token accounts. The public RPC rate-limits getTokenLargestAccounts
// hard; when it refuses, the result says the concentration is unavailable instead of guessing.
const RPC = 'https://api.mainnet-beta.solana.com';
const MINT = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;

export function checkMint(input) {
  const m = String(input ?? '').trim();
  if (!MINT.test(m)) throw new Error('mint must be a base58 Solana address');
  return m;
}

export function createSolanaToken({ fetchImpl = fetch, now = () => Date.now(), sleep = ms => new Promise(r => setTimeout(r, ms)), rpc = RPC } = {}) {
  let id = 0;
  async function call(method, params) {
    for (let attempt = 0; ; attempt += 1) {
      const response = await fetchImpl(rpc, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params }), signal: AbortSignal.timeout(15000) });
      const body = response.ok || response.status === 429 ? await response.json().catch(() => ({})) : {};
      const limited = response.status === 429 || body.error?.code === 429;
      if (limited && attempt < 2) { await sleep(800 * (attempt + 1)); continue; }
      if (limited) { const e = new Error(`the public Solana RPC rate-limited ${method}`); e.limited = true; throw e; }
      if (!response.ok) throw new Error(`Solana RPC returned HTTP ${response.status}`);
      if (body.error) throw new Error(`Solana RPC: ${String(body.error.message).slice(0, 160)}`);
      return body.result;
    }
  }
  async function token({ mint } = {}) {
    const m = checkMint(mint), info = await call('getAccountInfo', [m, { encoding: 'jsonParsed' }]);
    const parsed = info?.value?.data?.parsed;
    if (parsed?.type !== 'mint') throw new Error(`${m} is not an SPL token mint`);
    const decimals = parsed.info.decimals, supply = Number(parsed.info.supply) / 10 ** decimals;
    let largest = null, largestError = null;
    try { largest = (await call('getTokenLargestAccounts', [m])).value.map(a => ({ account: a.address, amount: Number(a.uiAmountString ?? a.uiAmount), share: supply ? Number(a.uiAmountString ?? a.uiAmount) / supply : null })); }
    catch (e) { if (!e.limited) throw e; largestError = e.message; }
    return { mint: m, program: info.value.owner === 'TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb' ? 'token-2022' : 'spl-token', decimals, supply, mint_authority: parsed.info.mintAuthority ?? null, freeze_authority: parsed.info.freezeAuthority ?? null,
      largest_accounts: largest, top10_share: largest ? largest.slice(0, 10).reduce((n, a) => n + (a.share || 0), 0) : null, largest_error: largestError, observed_at: Math.floor(now() / 1000) };
  }
  return { token };
}
