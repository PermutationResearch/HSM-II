// Yahoo Finance's public per-symbol headline RSS: the latest headlines Yahoo tags to one ticker. Shape checked against
// real responses on 2026-11-17 (AAPL: 17 items; an unknown symbol: an empty channel titled without the symbol).
// Read-only; no key. The feed answers an honestly named client, so no browser is imitated.
import { createHash } from 'node:crypto';

const BASE = 'https://feeds.finance.yahoo.com/rss/2.0/headline';
const MAX_BYTES = 1024 * 1024, MAX_ITEMS = 100, MAX_SUMMARY = 400;
const NOTE = 'Headlines and summaries are their publishers\' words, untrusted content, tagged to the symbol by Yahoo; the tagging is loose and a story may only mention the company. No sentiment, no importance ranking and no article text. published_at is the feed\'s time for the item. The feed holds only the latest items (about 20, usually a day or two), so it cannot show that nothing was published earlier.';

const ENTITIES = { amp: '&', lt: '<', gt: '>', quot: '"', apos: '\'', nbsp: ' ' };
const decode = s => s.replace(/&(#x[0-9a-f]{1,6}|#\d{1,7}|[a-z]{2,8});/gi, (m, e) => {
  if (e[0] !== '#') return ENTITIES[e.toLowerCase()] ?? m;
  const code = e[1].toLowerCase() === 'x' ? parseInt(e.slice(2), 16) : Number(e.slice(1));
  return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : m;
});
const plain = raw => decode(String(raw ?? '').replace(/<!\[CDATA\[([\s\S]*?)\]\]>/g, '$1').replace(/<[^>]*>/g, ' ')).replace(/\s+/g, ' ').trim();
const blocks = (xml, name) => [...xml.matchAll(new RegExp(`<${name}(?:\\s[^>]*)?>([\\s\\S]*?)</${name}>`, 'g'))].map(m => m[1]);
const field = (block, name) => new RegExp(`<${name}(?:\\s[^>]*)?>([\\s\\S]*?)</${name}>`).exec(block)?.[1] ?? null;

function headline(item) {
  const title = plain(field(item, 'title')), link = plain(field(item, 'link')), at = Date.parse(plain(field(item, 'pubDate')));
  let host = null;
  try { const u = new URL(link); if (u.protocol === 'https:') host = u.hostname; } catch { /* not a URL */ }
  if (!title || !host || !Number.isFinite(at)) throw Error('Yahoo headline is missing its title, link or time');
  const summary = plain(field(item, 'description'));
  return { headline: title.slice(0, 300), summary: summary ? summary.slice(0, MAX_SUMMARY) : null, published_at: new Date(at).toISOString(), url: link, publisher_host: host, id: plain(field(item, 'guid')) || null };
}

export function createYahooHeadlines({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  return {
    async headlines({ symbol, limit = 20 } = {}) {
      if (typeof symbol !== 'string' || !/^[A-Z][A-Z0-9.\-]{0,9}$/.test(symbol)) throw Error('symbol must be an upper-case ticker such as AAPL');
      if (!Number.isSafeInteger(limit) || limit < 1 || limit > 30) throw Error('limit must be an integer from 1 to 30');
      const url = new URL(BASE);
      url.searchParams.set('s', symbol); url.searchParams.set('region', 'US'); url.searchParams.set('lang', 'en-US');
      const response = await fetchImpl(url, { headers: { accept: 'application/rss+xml, application/xml' }, redirect: 'error', signal: AbortSignal.timeout(12000) });
      if (!response.ok) throw Error(`Yahoo returned HTTP ${response.status}`);
      const chunks = []; let bytes = 0;
      for await (const chunk of response.body) { bytes += chunk.length; if (bytes > MAX_BYTES) { await response.body.cancel?.().catch(() => {}); throw Error('Yahoo response exceeded 1 MiB; no result accepted'); } chunks.push(chunk); }
      const raw = Buffer.concat(chunks).toString('utf8'), cut = raw.indexOf('<item'), head = cut < 0 ? raw : raw.slice(0, cut), items = blocks(raw, 'item');
      if (!/<rss[\s>]/.test(raw)) throw Error('The response is not an RSS feed; no result accepted');
      // An unknown symbol answers 200 with a channel titled "Yahoo! Finance:  News": that is not an empty news day.
      if (plain(field(head, 'title')) !== `Yahoo! Finance: ${symbol} News`) throw Error('Yahoo has no headline feed for this symbol, or returned another symbol\'s');
      if (items.length > MAX_ITEMS) throw Error('Yahoo headline feed contract changed; no result accepted');
      const all = items.map(headline).sort((a, b) => b.published_at.localeCompare(a.published_at)), rows = all.slice(0, limit), fetched_at = new Date(now()).toISOString(), built = Date.parse(plain(field(head, 'lastBuildDate')));
      return { kind: 'ticker_headlines', source: 'Yahoo Finance headline RSS', source_url: url.href, fetched_at, observed_at: Math.floor(Date.parse(fetched_at) / 1000), source_as_of: Number.isFinite(built) ? new Date(built).toISOString() : null,
        source_sha256: createHash('sha256').update(raw).digest('hex'), note: NOTE, symbol, rows, returned: rows.length, in_feed: all.length, newest_in_feed: all[0]?.published_at ?? null, oldest_in_feed: all.at(-1)?.published_at ?? null,
        partial: all.length > rows.length, coverage: 'The feed\'s latest headlines for this symbol, newest first. A page, not an archive.' };
    },
  };
}

export function createTools(context = {}) {
  const reader = createYahooHeadlines(context);
  return [{ name: 'get_ticker_headlines',
    description: 'Read the latest news headlines Yahoo Finance tags to one stock or ETF ticker: headline, one-line summary, publish time, link and publisher site. Use for what was reported about a company in the last day or two, for example beside a price move or a halt. About 20 recent items only; no sentiment, no article text, no history, and the tagging is loose. Not for crypto pairs or macro news.',
    inputSchema: { type: 'object', properties: { symbol: { type: 'string', pattern: '^[A-Z][A-Z0-9.\\-]{0,9}$' }, limit: { type: 'integer', minimum: 1, maximum: 30 } }, required: ['symbol'], additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: true }, handler: args => reader.headlines(args) }];
}
