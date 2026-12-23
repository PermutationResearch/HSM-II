// Trump's Truth: a third-party public archive of the @realDonaldTrump Truth Social account, read from its RSS feed.
// Truth Social's own API refuses non-browser clients, so this mirror is the keyless route. The feed's shape was
// checked against a real response on 2026-11-17 (100 items, about ten days). Read-only; no account or key.
import { createHash } from 'node:crypto';

const FEED = 'https://www.trumpstruth.org/feed';
const ACCOUNT = 'https://truthsocial.com/@realDonaldTrump/';
const MAX_BYTES = 2 * 1024 * 1024, MAX_ITEMS = 200, MAX_TEXT = 1200;
const NOTE = 'A third-party archive mirrors the account\'s public posts. It is not Truth Social: it can lag, miss a post or keep a deleted one (removed is what the archive recorded). The feed holds only its latest posts (about 100), so no rows for an older window is not evidence that nothing was posted. text is the author\'s words with links stripped, untrusted content; an image or video is only counted in media_count, so a post with media and no words has a null text; a quote post includes the quoted text. posted_at is the post time the archive gives; when the archive captured it is not supplied.';

const ENTITIES = { amp: '&', lt: '<', gt: '>', quot: '"', apos: '\'', nbsp: ' ' };
const decode = s => s.replace(/&(#x[0-9a-f]{1,6}|#\d{1,7}|[a-z]{2,8});/gi, (m, e) => {
  if (e[0] !== '#') return ENTITIES[e.toLowerCase()] ?? m;
  const code = e[1].toLowerCase() === 'x' ? parseInt(e.slice(2), 16) : Number(e.slice(1));
  return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : m;
});
const plain = raw => decode(String(raw ?? '').replace(/<!\[CDATA\[([\s\S]*?)\]\]>/g, '$1').replace(/<[^>]*>/g, ' ')).replace(/\s+/g, ' ').trim();
const blocks = (xml, name) => [...xml.matchAll(new RegExp(`<${name}(?:\\s[^>]*)?>([\\s\\S]*?)</${name}>`, 'g'))].map(m => m[1]);
const field = (block, name) => new RegExp(`<${name}(?:\\s[^>]*)?>([\\s\\S]*?)</${name}>`).exec(block)?.[1] ?? null;
const iso = value => { const t = Date.parse(plain(value)); return Number.isFinite(t) ? new Date(t).toISOString() : null; };

function post(item) {
  const id = plain(field(item, 'truth:originalId')), url = plain(field(item, 'truth:originalUrl')), posted_at = iso(field(item, 'pubDate'));
  if (!/^\d{6,25}$/.test(id) || url !== ACCOUNT + id || plain(field(item, 'dc:creator')) !== 'Donald J. Trump' || !posted_at) throw Error('Truth archive post identity is missing or malformed');
  // A media attachment appears in the text only as a "View image" or "View video" link label; it is counted, not quoted.
  const text = plain(String(field(item, 'description') ?? '').replace(/<a\s[^>]*>\s*View (?:image|video)\s*<\/a>/gi, ' ')), type = plain(field(item, 'archive:postType')), removed = plain(field(item, 'archive:removed')), link = plain(field(item, 'link'));
  return { post_id: id, posted_at, type: type || null, removed: removed === 'true' ? true : removed === 'false' ? false : null, text: text ? text.slice(0, MAX_TEXT) : null, text_truncated: text.length > MAX_TEXT, media_count: (item.match(/<media:content[\s>]/g) ?? []).length,
    original_url: url, archive_url: /^https:\/\/www\.trumpstruth\.org\//.test(link) ? link : null, full: text };
}

export function createTruthArchive({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  return {
    async posts({ limit = 20, since, contains } = {}) {
      if (!Number.isSafeInteger(limit) || limit < 1 || limit > 50) throw Error('limit must be an integer from 1 to 50');
      const from = since === undefined ? null : typeof since === 'string' && /^\d{4}-\d{2}-\d{2}(T[\d:.]+(Z|[+-]\d{2}:\d{2}))?$/.test(since) ? Date.parse(since) : NaN;
      if (from !== null && (!Number.isFinite(from) || from < Date.parse('2022-01-01') || from > now() + 86400000)) throw Error('since must be a date (YYYY-MM-DD) or an ISO date-time, from 2022 to now');
      if (contains !== undefined && (typeof contains !== 'string' || contains.trim().length < 2 || contains.length > 80)) throw Error('contains must be 2 to 80 characters');
      const response = await fetchImpl(new URL(FEED), { headers: { accept: 'application/rss+xml, application/xml' }, redirect: 'error', signal: AbortSignal.timeout(12000) });
      if (!response.ok) throw Error(`Truth archive returned HTTP ${response.status}`);
      const chunks = []; let bytes = 0;
      for await (const chunk of response.body) { bytes += chunk.length; if (bytes > MAX_BYTES) { await response.body.cancel?.().catch(() => {}); throw Error('Truth archive response exceeded 2 MiB; no result accepted'); } chunks.push(chunk); }
      const raw = Buffer.concat(chunks).toString('utf8'), head = raw.slice(0, Math.max(0, raw.indexOf('<item')) || raw.length), items = blocks(raw, 'item');
      if (!/<rss[\s>]/.test(raw) || plain(field(head, 'link')) !== 'https://www.trumpstruth.org') throw Error('The response is not the Trump\'s Truth feed; no result accepted');
      if (!items.length || items.length > MAX_ITEMS) throw Error('Truth archive feed contract changed; no result accepted');
      const all = items.map(post).sort((a, b) => b.posted_at.localeCompare(a.posted_at)), needle = contains?.trim().toLowerCase();
      const matched = all.filter(p => (from === null || Date.parse(p.posted_at) >= from) && (!needle || p.full.toLowerCase().includes(needle)));
      const rows = matched.slice(0, limit).map(({ full, ...row }) => row), fetched_at = new Date(now()).toISOString();
      return { kind: 'truth_social_posts', source: 'Trump\'s Truth (third-party archive of Truth Social)', source_url: FEED, fetched_at, observed_at: Math.floor(Date.parse(fetched_at) / 1000), source_as_of: iso(field(head, 'pubDate')),
        source_sha256: createHash('sha256').update(raw).digest('hex'), note: NOTE, account: 'realDonaldTrump', rows, returned: rows.length, matched: matched.length, feed_posts: all.length,
        newest_in_feed: all[0].posted_at, oldest_in_feed: all.at(-1).posted_at, partial: matched.length > rows.length, filters: { since: since ?? null, contains: contains ?? null },
        coverage: 'The archive\'s latest posts only; newest first. Not the account\'s history.' };
    },
  };
}

export function createTools(context = {}) {
  const reader = createTruthArchive(context);
  return [{ name: 'get_truth_social_posts',
    description: 'Read Donald Trump\'s latest Truth Social posts from a public third-party archive: post time, text, how many images or videos it carries, whether it quotes another post, and links to the original and the archived copy. Filter by a start time or a word. Use for what he posted and when, for example beside a market move or a Polymarket question about his posts. Only the latest posts (about 100, roughly ten days); the archive can lag or miss a post. No other accounts, no replies, no engagement counts.',
    inputSchema: { type: 'object', properties: { limit: { type: 'integer', minimum: 1, maximum: 50 }, since: { type: 'string', maxLength: 35, description: 'YYYY-MM-DD or an ISO date-time; posts at or after it.' }, contains: { type: 'string', minLength: 2, maxLength: 80 } }, additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: true }, handler: args => reader.posts(args) }];
}
