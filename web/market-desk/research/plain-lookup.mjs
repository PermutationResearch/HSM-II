// Plain lookups without a model (owner, 2026-11-22: "the only software that survives is software that makes it
// incredibly frictionless and fast to get started and get value"). Measured that day from a clean home: the example
// "Show me the BTC order book." waited 17 s and failed with a raw 401 when no model was signed in, while the one tool it
// needs answered in 0.17-0.4 s with no key. A question that is nothing but a plain read of one known coin (its order
// book, price, funding, chart or liquidations) is answered by that tool directly; anything else, including any
// question with more to it ("why", a comparison, a window), still goes to the model.
//
// Pure: it only reads the question. The caller runs the tool through runInstant, which checks the tool is a read-only
// data source and validates the arguments, and falls back to a model turn when the read fails.

// Coins a plain lookup may name, with CoinGecko's id for the price read. A ticker outside this list goes to the model,
// so a word such as "the" or "me" is never read as a coin.
const COINS = Object.freeze({
  BTC: 'bitcoin', ETH: 'ethereum', SOL: 'solana', XRP: 'ripple', DOGE: 'dogecoin', BNB: 'binancecoin', ADA: 'cardano',
  HYPE: 'hyperliquid', AVAX: 'avalanche-2', LINK: 'chainlink', SUI: 'sui', LTC: 'litecoin',
});
const NAMES = Object.freeze({ bitcoin: 'BTC', ether: 'ETH', ethereum: 'ETH', solana: 'SOL', dogecoin: 'DOGE', cardano: 'ADA', litecoin: 'LTC' });

// Checked in order: "BTC price chart" is a chart, not a price.
const KINDS = [
  ['chart', /^(?:price\s+)?(?:chart|candles?|candlesticks?|price\s+history)$/],
  ['book', /^(?:order\s*book|book|depth|market\s+depth)$/],
  ['liquidations', /^liquidations?$/],
  ['funding', /^funding(?:\s+rates?)?$/],
  ['price', /^(?:price|quote|spot\s+price)$/],
];

const READS = {
  book: c => ({ name: 'get_backpack_depth', args: { symbol: `${c}_USDC` } }),
  price: c => ({ name: 'get_coingecko_quotes', args: { ids: [COINS[c]] } }),
  funding: c => ({ name: 'get_funding', args: { symbol: c } }),
  chart: c => ({ name: 'get_hyperliquid_candles', args: { coin: c, interval: '1h', days: 1 } }),
  liquidations: c => ({ name: 'liquidation_history', args: { coin: c } }),
};

const coinOf = word => {
  const w = String(word).replace(/^\$/, '');
  const ticker = NAMES[w.toLowerCase()] ?? w.toUpperCase();
  return Object.hasOwn(COINS, ticker) ? ticker : null;
};
const kindOf = words => { const w = words.trim().toLowerCase().replace(/\s+/g, ' '); return KINDS.find(([, re]) => re.test(w))?.[0] ?? null; };

/** The one read a plain lookup question asks for ({ kind, coin, name, args }), or null when it needs a model. */
export function plainLookup(question) {
  const q = String(question ?? '').trim();
  if (!q || q.length > 80) return null;
  const body = q.replace(/[?.!\s]+$/, '')
    .replace(/^(?:please\s+)?(?:(?:show|give|get|pull\s+up|open|check)(?:\s+me)?|what(?:'s|\s+is)|how\s+much\s+is)?\s*(?:the\s+)?(?:current\s+|latest\s+|live\s+)?/i, '')
    .replace(/\s+(?:now|right\s+now|today)$/i, '');
  // "BTC order book" or "order book for BTC" / "price of ETH".
  let m = /^(\$?[A-Za-z]{2,10})(?:'s)?\s+(.+)$/.exec(body), coin = m && coinOf(m[1]), kind = coin && kindOf(m[2]);
  if (!kind) { m = /^(.+?)\s+(?:of|for|on)\s+(\$?[A-Za-z]{2,10})$/i.exec(body); coin = m && coinOf(m[2]); kind = coin && kindOf(m[1]); }
  // "How much is bitcoin": a bare coin after "how much is" is its price.
  if (!kind && /^how\s+much\s+is\s/i.test(q) && coinOf(body)) { coin = coinOf(body); kind = 'price'; }
  return kind ? { kind, coin, ...READS[kind](coin) } : null;
}

// One line that answers the question from the read itself, shown above where it came from. Null when a figure it
// needs is missing; the card is then the whole answer.
const num = v => (typeof v === 'number' && Number.isFinite(v) ? v : null);
const fmt = v => v.toLocaleString('en-US', { maximumFractionDigits: Math.abs(v) >= 100 ? 2 : 6 });
const signed = (v, digits = 2) => `${v >= 0 ? '+' : ''}${v.toFixed(digits)}%`;
const usd = v => (Math.abs(v) >= 1e6 ? `$${(v / 1e6).toFixed(2)}M` : Math.abs(v) >= 1e3 ? `$${(v / 1e3).toFixed(1)}K` : `$${fmt(v)}`);

/** A one-line answer from a plain lookup's result, or null when a figure it needs is missing. */
export function plainSummary({ kind, coin }, data) {
  const d = data ?? {};
  if (kind === 'book') {
    const bid = num(d.best_bid), ask = num(d.best_ask);
    return bid !== null && ask !== null ? `${coin} on Backpack: best bid ${fmt(bid)}, best ask ${fmt(ask)}, spread ${fmt(+(ask - bid).toPrecision(6))}.` : null;
  }
  if (kind === 'price') {
    const row = Array.isArray(d.rows) ? d.rows[0] : null, price = num(row?.price), change = num(row?.change_24h_pct);
    return price === null ? null : `${coin} is $${fmt(price)}${change === null ? '' : ` (${signed(change)} over 24 hours)`} on CoinGecko.`;
  }
  if (kind === 'funding') {
    const now = num(d.current?.rate_pct), year = num(d.mean_annualized_pct), payments = Array.isArray(d.history) ? d.history.length : 0;
    const venue = d.venue === 'hyperliquid' ? 'Hyperliquid' : d.venue || 'the venue';
    return now === null ? null : `${coin} funding on ${venue}: ${signed(now, 5)} per ${d.interval_hours === 1 ? 'hour' : 'payment'} now${year !== null && payments ? `; ${signed(year)} a year on average over the last ${payments} payments` : ''}.`;
  }
  if (kind === 'chart') {
    const last = num(d.last_close), change = num(d.change_pct), hi = num(d.period_high), lo = num(d.period_low);
    const span = d.covered_days === 1 ? 'day' : `${d.covered_days} days`;
    return last === null ? null : `${coin} last traded ${fmt(last)} on Hyperliquid${change === null ? '' : `, ${signed(change)} over the last ${span}`}${hi !== null && lo !== null ? `, range ${fmt(lo)} to ${fmt(hi)}` : ''}.`;
  }
  if (kind === 'liquidations') {
    const long = num(d.long_usd), short = num(d.short_usd), hours = num(d.to) !== null && num(d.from) !== null ? Math.round((d.to - d.from) / 3600) : null;
    return d.covered && long !== null && short !== null ? `${coin} liquidations${hours ? ` over the last ${hours} hours` : ''} on Coinalyze: longs ${usd(long)}, shorts ${usd(short)}.` : null;
  }
  return null;
}
