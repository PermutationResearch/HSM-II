// Sextant certified swap quotes (2026-11-08): executable prices at size from a locally running Sextant solver
// (github.com/labrinyang/sextant), which prices exact integer models of every pool at one block, splits the trade
// across pools and returns a duality-gap certificate with each quote: a bound on how far the split can be from the
// best split over the same pool graph. This reader is quote-only by construction: it never sends `recipient`, so
// the solver returns a quote and builds no transaction, and any caller argument naming a recipient or a wallet is
// refused here rather than forwarded. The certificate measures; it gates nothing. Its bound counts arbitrage among
// the graph's pools that no path plan trades, so on thin tokens a large gap says little about the quote, and Ekubo
// pools have no certificate model yet: the gap is always reported with that scope, never as a quality grade.
// Sextant is early software (released 2026-11-07, "not yet the production solver"), so quotes are labeled as such.
//
// 2026-11-09: response fields follow the solver's source (src/quotes/wire.rs, camelCase): amountOutNet and
// amountOutGross, not amountOut; route[] legs carry shareBps, amountIn, amountOut and hops; the certificate carries
// status, gapBps, gapWei and boundWei. The tools live here beside the reader so core only spreads them.
const DEFAULT_BASE = 'http://127.0.0.1:8899';
const NATIVE = '0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee';
export const SEXTANT_CHAINS = Object.freeze({ robinhood: 4663, ethereum: 1, bsc: 56 });
const CHAIN_NAMES = Object.freeze({ 4663: 'Robinhood Chain', 1: 'Ethereum', 56: 'BNB Chain' });
const NATIVE_SYMBOL = Object.freeze({ 4663: 'ETH', 1: 'ETH', 56: 'BNB' });
const ADDRESS = /^0x[0-9a-f]{40}$/i;
// Well-known tokens off Robinhood Chain (2026-11-11): a chat asked for 50k USDC to ETH on Ethereum, passed the USDC address
// without decimals and got no quote. These resolve by ticker or address with their decimals; any other token still
// needs its 0x address and decimals_in.
const KNOWN = Object.freeze({
  1: { USDC: ['0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48', 6], USDT: ['0xdac17f958d2ee523a2206206994597c13d831ec7', 6], DAI: ['0x6b175474e89094c44da98b954eedeac495271d0f', 18],
    WETH: ['0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2', 18], WBTC: ['0x2260fac5e5542a773aa44fbcfedf7c193bc2c599', 8] },
  56: { USDT: ['0x55d398326f99059ff775485246999027b3197955', 18], USDC: ['0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d', 18], WBNB: ['0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c', 18] } });
const DIGITS = /^\d+$/;

export function chainId(chain = 'robinhood') {
  const id = typeof chain === 'number' ? chain : SEXTANT_CHAINS[String(chain).toLowerCase().replace(/\s+chain$/, '').trim()];
  if (!Object.values(SEXTANT_CHAINS).includes(id)) throw new Error(`chain must be one of ${Object.keys(SEXTANT_CHAINS).join(', ')}`);
  return id;
}
export function checkAddress(value, name) {
  if (typeof value === 'string' && value.toLowerCase() === NATIVE) return NATIVE;
  if (typeof value !== 'string' || !ADDRESS.test(value)) throw new Error(`${name} must be a token address (0x followed by 40 hex characters), or the native coin ${NATIVE}`);
  return value.toLowerCase();
}
export function checkAmountIn(value) {
  const text = typeof value === 'bigint' ? value.toString() : String(value ?? '');
  if (!DIGITS.test(text) || BigInt(text) <= 0n) throw new Error('amount_in must be a positive integer string in the input token\'s smallest unit');
  return text;
}
const intOrNull = v => (v === undefined || v === null || !DIGITS.test(String(v)) ? null : String(v));
const numOrNull = v => { const n = Number(v); return v === undefined || v === null || v === '' || !Number.isFinite(n) ? null : n; };

/** Whole-unit amount ("250", "1.5") to the smallest unit, exactly, or an error naming the problem. */
export function toUnits(amount, decimals) {
  const text = String(amount ?? '').trim();
  if (!/^\d+(\.\d+)?$/.test(text)) throw new Error('amount must be a positive number of whole tokens, such as 250 or 1.5');
  if (!Number.isInteger(decimals) || decimals < 0 || decimals > 36) throw new Error('amount needs the input token\'s decimals; pass decimals_in or amount_in in the smallest unit');
  const [whole, frac = ''] = text.split('.');
  if (frac.length > decimals) throw new Error(`amount has more than ${decimals} decimal places`);
  const units = BigInt(whole) * 10n ** BigInt(decimals) + BigInt((frac + '0'.repeat(decimals)).slice(0, decimals) || '0');
  if (units <= 0n) throw new Error('amount must be greater than zero');
  return units.toString();
}

/** Smallest-unit integer string to a whole-unit decimal string, exactly, trimmed; null without decimals. */
export function fromUnits(units, decimals) {
  if (units === null || units === undefined || !DIGITS.test(String(units)) || !Number.isInteger(decimals)) return null;
  const v = BigInt(units), base = 10n ** BigInt(decimals), frac = (v % base).toString().padStart(decimals, '0').replace(/0+$/, '');
  return frac ? `${v / base}.${frac}` : String(v / base);
}

/** Effective out-per-in price as a decimal string, computed in integers; null unless both decimals are supplied. */
export function effectivePrice(amountIn, amountOut, decimalsIn, decimalsOut) {
  if (amountOut === null || !Number.isInteger(decimalsIn) || !Number.isInteger(decimalsOut) || BigInt(amountIn) === 0n) return null;
  const scaled = BigInt(amountOut) * 10n ** BigInt(decimalsIn) * 10n ** 6n / (BigInt(amountIn) * 10n ** BigInt(decimalsOut));
  return `${scaled / 10n ** 6n}.${String(scaled % 10n ** 6n).padStart(6, '0')}`;
}

const hopOf = h => ({ protocol: h?.protocol ?? null, venue: h?.venue ?? null, pool: typeof h?.pool === 'string' ? h.pool : null,
  fee_bps: numOrNull(h?.feeBps) ?? (numOrNull(h?.feePpm) === null ? null : numOrNull(h.feePpm) / 100), token_in: h?.tokenIn ?? null, token_out: h?.tokenOut ?? null });

/** One quote as the tools return it, from the solver's QuoteResponse. Amounts stay integer strings in the smallest
 * unit; *_units fields are the same amounts in whole tokens when decimals are known. */
export function quoteRow(body, { chain_id, token_in, token_out, amount_in, decimals_in, decimals_out, symbol_in = null, symbol_out = null, now }) {
  const amount_out = intOrNull(body?.amountOutNet) ?? intOrNull(body?.amountOutGross);
  const cert = body?.certificate && typeof body.certificate === 'object' ? body.certificate : null;
  const legs = Array.isArray(body?.route) ? body.route.slice(0, 12).map(leg => ({ share_bps: numOrNull(leg?.shareBps), amount_in: intOrNull(leg?.amountIn), amount_out: intOrNull(leg?.amountOut),
    hops: Array.isArray(leg?.hops) ? leg.hops.slice(0, 6).map(hopOf) : [] })) : [];
  const units = v => fromUnits(v, decimals_out), n = v => (v === null ? null : Number(v));
  return { kind: 'swap_quote', source: 'Sextant (local solver)', experimental: true, chain_id, chain: CHAIN_NAMES[chain_id] || String(chain_id),
    token_in, token_out, symbol_in, symbol_out, decimals_in: Number.isInteger(decimals_in) ? decimals_in : null, decimals_out: Number.isInteger(decimals_out) ? decimals_out : null,
    amount_in, amount_in_units: fromUnits(amount_in, decimals_in),
    amount_out, amount_out_units: units(amount_out),
    amount_out_gross: intOrNull(body?.amountOutGross), min_amount_out: intOrNull(body?.minAmountOutNet), min_amount_out_units: units(intOrNull(body?.minAmountOutNet)),
    mid_amount_out: intOrNull(body?.midAmountOut), mid_amount_out_units: units(intOrNull(body?.midAmountOut)),
    effective_price: effectivePrice(amount_in, amount_out, decimals_in, decimals_out),
    // Number twins of the exact strings, so an answer can cite them: strings get no reference token (2026-11-11).
    amount_in_tokens: n(fromUnits(amount_in, decimals_in)), amount_out_tokens: n(units(amount_out)), min_amount_out_tokens: n(units(intOrNull(body?.minAmountOutNet))),
    mid_amount_out_tokens: n(units(intOrNull(body?.midAmountOut))), effective_price_value: n(effectivePrice(amount_in, amount_out, decimals_in, decimals_out)),
    price_impact_bps: numOrNull(body?.priceImpactBps), slippage_bps: numOrNull(body?.slippageBps), fee_bps: numOrNull(body?.feeBps),
    liquidity_source: body?.liquiditySource ?? null, legs,
    certificate: cert ? { status: cert.status ?? null, gap_bps: numOrNull(cert.gapBps), gap_units: units(intOrNull(cert.gapWei)), bound_units: units(intOrNull(cert.boundWei)), scope: cert.scope ?? null, mode: cert.mode ?? null } : null,
    block: numOrNull(body?.block), block_timestamp: numOrNull(body?.blockTimestamp), observed_at: Math.floor(now() / 1000),
    issues: Array.isArray(body?.issues) ? body.issues.slice(0, 5).map(i => (typeof i === 'string' ? i : String(i?.message ?? i?.code ?? JSON.stringify(i)).slice(0, 200))) : [],
    note: 'Executable-price estimate at one block from exact pool models, split across pools; not a mid price and not a guarantee. The certificate bounds this split against the best split over the same pool graph; it counts untaken arbitrage, so thin-token gaps overstate, and Ekubo pools sit outside the certificate model. Quote only: no transaction was built.' };
}

export function createSextant({ fetchImpl = fetch, now = () => Date.now(), baseUrl = process.env.SEXTANT_URL || DEFAULT_BASE } = {}) {
  const base = String(baseUrl).replace(/\/$/, '');
  async function request(path, init) {
    let response;
    try { response = await fetchImpl(`${base}${path}`, { ...init, signal: AbortSignal.timeout(20000) }); }
    catch (error) { throw new Error(`Sextant is not reachable at ${base}: start the local solver (cargo run --release with SOLVER_CHAIN set) or set SEXTANT_URL${error?.message ? ` (${String(error.message).slice(0, 80)})` : ''}`); }
    const text = await response.text();
    let body = null;
    try { body = text ? JSON.parse(text) : null; } catch { body = null; }
    if (response.ok) return body;
    const detail = String(body?.error ?? body?.message ?? text ?? '').slice(0, 200);
    if (response.status === 400) throw new Error(`Sextant refused the quote request${detail ? `: ${detail}` : ''}`);
    if (response.status === 409) throw new Error(`This Sextant process serves another chain${body?.chain ? ` (${body.chain})` : ''}; one process prices one chain`);
    if (response.status === 422) throw new Error(`Sextant found no route for this pair at this size${detail ? `: ${detail}` : ''}`);
    if (response.status === 501) throw new Error('This Sextant process does not serve quotes');
    if (response.status === 502) throw new Error('Sextant could not reach its chain RPC');
    if (response.status === 503) throw new Error(`Sextant is not ready or at capacity${response.headers.get('retry-after') ? ` (retry after ${response.headers.get('retry-after')}s)` : ''}`);
    if (response.status === 504) throw new Error('Sextant quote ran out of time');
    throw new Error(`Sextant returned HTTP ${response.status}${detail ? `: ${detail}` : ''}`);
  }

  async function quote(args = {}) {
    // The execution boundary is enforced here, not by convention: nothing addressed to a wallet ever leaves.
    for (const key of Object.keys(args)) if (/recipient|wallet|private|signer|sender|origin/i.test(key)) throw new Error(`get_swap_quote is quote-only and refuses the argument "${key}"`);
    const { chain = 'robinhood', token_in, token_out, amount_in, slippage_bps = 50, decimals_in, decimals_out, symbol_in, symbol_out } = args;
    const id = chainId(chain), tokenIn = checkAddress(token_in, 'token_in'), tokenOut = checkAddress(token_out, 'token_out');
    if (tokenIn === tokenOut) throw new Error('token_in and token_out must differ');
    const amountIn = checkAmountIn(amount_in);
    const slip = Number.isInteger(slippage_bps) && slippage_bps >= 0 && slippage_bps <= 10000 ? slippage_bps : 50;
    const body = await request('/quote', { method: 'POST', headers: { 'content-type': 'application/json', 'x-quote-timeout-ms': '15000' },
      body: JSON.stringify({ chainId: id, tokenIn, tokenOut, amountIn, slippageBps: slip }) });
    if (!body || typeof body !== 'object') throw new Error('Sextant returned an empty quote');
    return quoteRow(body, { chain_id: id, token_in: tokenIn, token_out: tokenOut, amount_in: amountIn, decimals_in, decimals_out, symbol_in, symbol_out, now });
  }

  async function health() {
    let body;
    try { body = await request('/health', { method: 'GET' }); }
    catch (error) { return { kind: 'sextant_health', source: 'Sextant (local solver)', base_url: base, ready: false, reachable: !/not reachable/.test(error.message), error: error.message, observed_at: Math.floor(now() / 1000), note: 'Quotes need a running Sextant process for the chain asked about.' }; }
    return { kind: 'sextant_health', source: 'Sextant (local solver)', base_url: base, reachable: true, ready: body?.ready === true, chain: body?.chain ?? null, chain_id: numOrNull(body?.chainId),
      chain_verified: body?.chainVerified ?? null, rpc_ready: body?.rpcReady ?? null, indexer_ready: body?.indexerReady ?? null,
      protocols: Array.isArray(body?.capabilities?.protocols) ? body.capabilities.protocols.slice(0, 20) : [], pairs: Array.isArray(body?.pairs) ? body.pairs.length : null,
      observed_at: Math.floor(now() / 1000), note: 'One Sextant process serves one chain; readiness here covers only the chain that process was started with.' };
  }

  return { quote, health };
}

const TOKEN = { type: 'string', maxLength: 64, description: 'A 0x token address, ETH (BNB on BNB Chain) for the native coin, on Robinhood Chain a stock ticker such as NVDA, on Ethereum USDC, USDT, DAI, WETH or WBTC, on BNB Chain USDT, USDC or WBNB' };
const object = (properties, required = []) => ({ type: 'object', properties, required, additionalProperties: false });

/** The two research tools. `resolve({symbol})` turns a Robinhood stock ticker into its official token address and
 * `meta(address)` reads its decimals and symbol on Robinhood Chain; elsewhere the caller passes addresses and decimals. */
export function sextantTools(sextant, { resolve = null, meta = null } = {}) {
  async function side(value, id, decimals) {
    const text = String(value ?? '').trim();
    if (!text) throw new Error('token_in and token_out are required');
    if (/^(eth|bnb|native)$/i.test(text) || text.toLowerCase() === NATIVE) return { address: NATIVE, symbol: NATIVE_SYMBOL[id], decimals: Number.isInteger(decimals) ? decimals : 18 };
    let address = ADDRESS.test(text) ? text.toLowerCase() : null, symbol = address ? null : text.toUpperCase();
    const known = KNOWN[id] || {};
    if (!address && known[symbol]) address = known[symbol][0];
    if (!address) {
      if (id !== 4663 || !resolve) throw new Error(`${text} is not an address; on ${CHAIN_NAMES[id]} pass the 0x token address${Object.keys(known).length ? ` (or one of ${Object.keys(known).join(', ')})` : ''}`);
      address = String(await resolve({ symbol: text })).toLowerCase();
    }
    let dec = Number.isInteger(decimals) ? decimals : null;
    const match = Object.entries(known).find(([, [a]]) => a === address);
    if (match) { symbol = match[0]; dec ??= match[1][1]; }
    if (id === 4663 && meta && (dec === null || !symbol)) { const m = await meta(address).catch(() => null); if (dec === null && Number.isInteger(m?.decimals)) dec = m.decimals; symbol ||= m?.symbol || null; }
    return { address, symbol, decimals: dec };
  }
  return [
    { name: 'get_swap_quote', description: 'Price a swap at a given size with the local Sextant solver: the output you would receive across pools at one block, the split between pools, price impact, and a certificate bounding how far that split is from the best split over the same pools. Robinhood Chain (stock tokens such as NVDA, priced against ETH or a token address), Ethereum and BNB Chain. Use for what a trade of a given size costs on chain, slippage or price impact at size; not for reference or mid prices. Quote only: it never builds a transaction.',
      inputSchema: object({ chain: { type: 'string', enum: Object.keys(SEXTANT_CHAINS) }, token_in: TOKEN, token_out: TOKEN,
        amount: { type: 'string', pattern: '^\\d+(\\.\\d+)?$', description: 'Input size in whole tokens, such as 250 or 1.5' },
        amount_in: { type: 'string', pattern: '^\\d+$', description: 'Input size in the smallest unit, instead of amount' },
        decimals_in: { type: 'integer', minimum: 0, maximum: 36 }, decimals_out: { type: 'integer', minimum: 0, maximum: 36 },
        slippage_bps: { type: 'integer', minimum: 0, maximum: 10000 } }, ['token_in', 'token_out']),
      annotations: { readOnlyHint: true, openWorldHint: false },
      handler: async (args = {}) => {
        const id = chainId(args.chain || 'robinhood'), a = await side(args.token_in, id, args.decimals_in), b = await side(args.token_out, id, args.decimals_out);
        if (args.amount === undefined && args.amount_in === undefined) throw new Error('amount (whole tokens) or amount_in (smallest unit) is required');
        const amount_in = args.amount_in !== undefined ? checkAmountIn(args.amount_in) : toUnits(args.amount, a.decimals);
        return sextant.quote({ chain: id, token_in: a.address, token_out: b.address, amount_in, slippage_bps: args.slippage_bps, decimals_in: a.decimals, decimals_out: b.decimals, symbol_in: a.symbol, symbol_out: b.symbol });
      } },
    { name: 'get_sextant_health', description: 'Status of the local Sextant solver process itself: running, ready, which chain it serves. Only for questions about the solver; to price a trade call get_swap_quote directly, which reports a stopped solver on its own.',
      inputSchema: object({}), annotations: { readOnlyHint: true, openWorldHint: false }, handler: () => sextant.health() },
  ];
}
