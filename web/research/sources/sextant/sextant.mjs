// Sextant certified swap quotes (2026-11-08): executable prices at size from a locally running Sextant solver
// (github.com/labrinyang/sextant), which prices exact integer models of every pool at one block, splits the trade
// across pools and returns a duality-gap certificate with each quote: a bound on how far the split can be from the
// best split over the same pool graph. This reader is quote-only by construction: it never sends `recipient`, so
// the solver returns a quote and builds no transaction, and any caller argument naming a recipient or a wallet is
// refused here rather than forwarded. The certificate measures; it gates nothing. Its bound counts arbitrage among
// the graph's pools that no path plan trades, so on thin tokens a large gap says little about the quote, and Ekubo
// pools have no certificate model yet: the gap is always reported with that scope, never as a quality grade.
// Sextant is early software (released 2026-11-07, "not yet the production solver"), so quotes are labeled as such.
const DEFAULT_BASE = 'http://127.0.0.1:8899';
const NATIVE = '0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee';
export const SEXTANT_CHAINS = Object.freeze({ robinhood: 4663, ethereum: 1, bsc: 56 });
const ADDRESS = /^0x[0-9a-f]{40}$/i;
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
const firstOf = (body, keys) => { for (const key of keys) if (body?.[key] !== undefined && body?.[key] !== null) return body[key]; return null; };

/** Effective out-per-in price as a decimal string, computed in integers; null unless both decimals are supplied. */
export function effectivePrice(amountIn, amountOut, decimalsIn, decimalsOut) {
  if (amountOut === null || !Number.isInteger(decimalsIn) || !Number.isInteger(decimalsOut)) return null;
  const scaled = BigInt(amountOut) * 10n ** BigInt(decimalsIn) * 10n ** 6n / (BigInt(amountIn) * 10n ** BigInt(decimalsOut));
  return `${scaled / 10n ** 6n}.${String(scaled % 10n ** 6n).padStart(6, '0')}`;
}

/** One quote as the tools return it: the solver's payload stays whole under `raw`; the fields lifted out are the
 * ones the README guarantees (the certificate, the snapshot's serving path and block). */
export function quoteRow(body, { chain_id, token_in, token_out, amount_in, decimals_in, decimals_out, now }) {
  const amount_out = firstOf(body, ['amountOut', 'amount_out', 'outputAmount', 'outAmount']);
  const certificate = firstOf(body, ['certificate', 'dualityGap', 'duality_gap', 'gap']);
  return { kind: 'swap_quote', source: 'Sextant (local solver)', experimental: true, chain_id, token_in, token_out, amount_in,
    amount_out: amount_out === null ? null : String(amount_out),
    effective_price: effectivePrice(amount_in, amount_out === null ? null : String(amount_out), decimals_in, decimals_out),
    legs: firstOf(body, ['legs', 'routes']) ?? body?.route?.legs ?? null,
    certificate, block: firstOf(body, ['block']) ?? body?.meta?.block ?? body?.simulation?.block ?? null,
    meta_source: body?.meta?.source ?? null, observed_at: Math.floor(now() / 1000), raw: body,
    note: 'Executable-price estimate at one block from exact pool models, split across pools; not a mid price and not a guarantee. The certificate bounds this split against the best split over the same pool graph; it counts untaken arbitrage, so thin-token gaps overstate, and Ekubo pools sit outside the certificate model. Quote-only: no transaction was built.' };
}

export function createSextant({ fetchImpl = fetch, now = () => Date.now(), baseUrl = process.env.SEXTANT_URL || DEFAULT_BASE } = {}) {
  const base = String(baseUrl).replace(/\/$/, '');
  async function request(path, init) {
    const response = await fetchImpl(`${base}${path}`, { ...init, signal: AbortSignal.timeout(20000) });
    const text = await response.text();
    let body = null;
    try { body = text ? JSON.parse(text) : null; } catch { body = null; }
    if (response.ok) return body;
    const detail = String(body?.error ?? body?.message ?? text ?? '').slice(0, 200);
    if (response.status === 400) throw new Error(`Sextant refused the quote request${detail ? `: ${detail}` : ''}`);
    if (response.status === 422) throw new Error(`Sextant found no route for this pair at this size${detail ? `: ${detail}` : ''}`);
    if (response.status === 502) throw new Error('Sextant could not reach its chain RPC');
    if (response.status === 503) throw new Error(`Sextant is at capacity or its RPC is${response.headers.get('retry-after') ? ` (retry after ${response.headers.get('retry-after')}s)` : ''}`);
    if (response.status === 504) throw new Error('Sextant quote ran out of time');
    throw new Error(`Sextant returned HTTP ${response.status}${detail ? `: ${detail}` : ''}`);
  }

  async function quote(args = {}) {
    // The execution boundary is enforced here, not by convention: nothing addressed to a wallet ever leaves.
    for (const key of Object.keys(args)) if (/recipient|wallet|private|signer/i.test(key)) throw new Error(`get_swap_quote is quote-only and refuses the argument "${key}"`);
    const { chain = 'robinhood', token_in, token_out, amount_in, slippage_bps = 50, decimals_in, decimals_out } = args;
    const id = chainId(chain), tokenIn = checkAddress(token_in, 'token_in'), tokenOut = checkAddress(token_out, 'token_out');
    if (tokenIn === tokenOut) throw new Error('token_in and token_out must differ');
    const amountIn = checkAmountIn(amount_in);
    const slip = Number.isInteger(slippage_bps) && slippage_bps >= 0 && slippage_bps <= 10000 ? slippage_bps : 50;
    const body = await request('/quote', { method: 'POST', headers: { 'content-type': 'application/json', 'x-quote-timeout-ms': '15000' },
      body: JSON.stringify({ chainId: id, tokenIn, tokenOut, amountIn, slippageBps: slip }) });
    if (!body || typeof body !== 'object') throw new Error('Sextant returned an empty quote');
    return quoteRow(body, { chain_id: id, token_in: tokenIn, token_out: tokenOut, amount_in: amountIn, decimals_in, decimals_out, now });
  }

  async function health() {
    const body = await request('/health', { method: 'GET' });
    return { kind: 'sextant_health', source: 'Sextant (local solver)', base_url: base, observed_at: Math.floor(now() / 1000), raw: body,
      note: 'One Sextant process serves one chain; readiness here covers only the chain that process was started with.' };
  }

  return { quote, health };
}
