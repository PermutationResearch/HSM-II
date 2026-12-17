// The feed structure is the archive's real one (read 2026-11-17); the post text here is invented, not anyone's words.
// No network and no credentials.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createTruthArchive, createTools } from './truth-archive.mjs';

const item = ({ id = '117634065135557984', text = '<p>An example post about trade &amp; tariffs.</p>', at = 'Tue, 17 Nov 2026 22:09:46 +0000', type = 'original', removed = 'false', creator = 'Donald J. Trump', url, link = 'https://www.trumpstruth.org/statuses/43613' } = {}) =>
  `<item><title><![CDATA[An example post]]></title><link>${link}</link><description><![CDATA[${text}]]></description><dc:creator>${creator}</dc:creator><guid>${link}</guid><pubDate>${at}</pubDate><truth:originalUrl>${url ?? `https://truthsocial.com/@realDonaldTrump/${id}`}</truth:originalUrl><truth:originalId>${id}</truth:originalId><archive:postType>${type}</archive:postType><archive:removed>${removed}</archive:removed></item>`;
const feed = (items, link = 'https://www.trumpstruth.org') => `<?xml version="1.0" encoding="UTF-8"?><rss version="2.0"><channel><atom:link href="https://www.trumpstruth.org/feed" rel="self" /><title><![CDATA[Trump’s Truth - Latest Posts]]></title><link>${link}</link><pubDate>Tue, 17 Nov 2026 22:10:00 +0000</pubDate>${items.join('')}</channel></rss>`;
const older = item({ id: '117600000000000001', at: 'Sat, 14 Nov 2026 13:00:00 +0000', type: 'quote', text: '<p><span>RT: https://truthsocial.com/users/someone/statuses/1</span></p><blockquote><p>A quoted line about <a href="https://example.com/x">ENERGY</a> prices.</p></blockquote>' });
const reader = (xml, extra = {}) => createTruthArchive({ fetchImpl: async () => new Response(xml), now: () => Date.parse('2026-11-17T22:15:00Z'), ...extra });

test('posts come newest first as plain text, with both links and the feed\'s own build time', async () => {
  let request;
  const r = await reader(null, { fetchImpl: async (url, options) => { request = { url, options }; return new Response(feed([older, item()])); } }).posts();
  assert.equal(request.url.href, 'https://www.trumpstruth.org/feed'); assert.equal(request.options.redirect, 'error'); assert.ok(request.options.signal);
  assert.deepEqual(r.rows.map(p => p.post_id), ['117634065135557984', '117600000000000001']);
  assert.deepEqual(r.rows[0], { post_id: '117634065135557984', posted_at: '2026-11-17T22:09:46.000Z', type: 'original', removed: false, text: 'An example post about trade & tariffs.', text_truncated: false, media_count: 0,
    original_url: 'https://truthsocial.com/@realDonaldTrump/117634065135557984', archive_url: 'https://www.trumpstruth.org/statuses/43613' });
  assert.deepEqual([r.rows[1].type, r.rows[1].text], ['quote', 'RT: https://truthsocial.com/users/someone/statuses/1 A quoted line about ENERGY prices.'], 'markup is stripped, the quoted text is kept');
  assert.deepEqual([r.kind, r.account, r.returned, r.matched, r.feed_posts, r.partial, r.newest_in_feed, r.oldest_in_feed], ['truth_social_posts', 'realDonaldTrump', 2, 2, 2, false, '2026-11-17T22:09:46.000Z', '2026-11-14T13:00:00.000Z']);
  assert.deepEqual([r.source_as_of, r.fetched_at], ['2026-11-17T22:10:00.000Z', '2026-11-17T22:15:00.000Z']);
  assert.match(r.source_sha256, /^[a-f0-9]{64}$/); assert.match(r.note, /not Truth Social[\s\S]*not evidence that nothing was posted/);
});

test('since and contains narrow the page; a limit below the matches says so', async () => {
  const xml = feed([item(), older, item({ id: '117500000000000002', at: 'Mon, 09 Nov 2026 09:00:00 +0000', text: '<p>Another example about energy.</p>' })]);
  assert.deepEqual((await reader(xml).posts({ since: '2026-11-14' })).rows.map(p => p.post_id), ['117634065135557984', '117600000000000001']);
  assert.deepEqual((await reader(xml).posts({ since: '2026-11-14T13:00:01Z' })).rows.map(p => p.post_id), ['117634065135557984']);
  const energy = await reader(xml).posts({ contains: 'Energy', limit: 1 });
  assert.deepEqual([energy.rows.map(p => p.post_id), energy.matched, energy.returned, energy.partial], [['117600000000000001'], 2, 1, true]);
  const none = await reader(xml).posts({ contains: 'zebra' });
  assert.deepEqual([none.rows, none.matched, none.feed_posts], [[], 0, 3], 'no match inside the page is an empty page, with the page size beside it');
});

test('a post without text, an unreadable flag or a foreign link stays null; long text is cut and marked', async () => {
  const media = item({ id: '117600000000000033', at: 'Sun, 15 Nov 2026 10:00:00 +0000', text: '<p></p><p><a href="https://files.example/a.jpg">View image</a></p><p><a href="https://files.example/b.mp4">View video</a></p>' }).replace('</item>', '<media:content url="https://files.example/a.jpg" /><media:content url="https://files.example/b.mp4" /></item>');
  const m = (await reader(feed([media])).posts()).rows[0];
  assert.deepEqual([m.text, m.media_count], [null, 2], 'a post that is only media has no words: the link labels are not its text');
  const r = await reader(feed([item({ text: '', type: '', removed: 'maybe', link: 'https://elsewhere.example/1' }), item({ id: '117600000000000009', at: 'Mon, 16 Nov 2026 10:00:00 +0000', text: `<p>${'word '.repeat(400)}</p>` })])).posts();
  assert.deepEqual([r.rows[0].text, r.rows[0].text_truncated, r.rows[0].type, r.rows[0].removed, r.rows[0].archive_url], [null, false, null, null, null]);
  assert.deepEqual([r.rows[1].text.length, r.rows[1].text_truncated], [1200, true]);
});

test('bad input fails before any network request', async () => {
  let calls = 0; const r = createTruthArchive({ fetchImpl: () => { calls++; throw Error('network must not run'); }, now: () => Date.parse('2026-11-17T22:15:00Z') });
  for (const args of [{ limit: 0 }, { limit: 51 }, { limit: 2.5 }, { since: 'yesterday' }, { since: '2021-12-31' }, { since: '2027-01-01' }, { since: 20261117 }, { contains: 'x' }, { contains: 'y'.repeat(81) }, { contains: 5 }]) await assert.rejects(r.posts(args), JSON.stringify(args));
  assert.equal(calls, 0);
});

test('another account, a changed feed or an empty feed are refused, never an empty success', async () => {
  for (const bad of [item({ url: 'https://truthsocial.com/@someoneelse/117634065135557984' }), item({ creator: 'Someone Else' }), item({ id: 'abc' }), item({ at: 'soon' }), item({ url: 'https://truthsocial.com/@realDonaldTrump/1' })])
    await assert.rejects(reader(feed([bad])).posts(), /identity is missing or malformed/);
  await assert.rejects(reader(feed([item()], 'https://mirror.example')).posts(), /not the Trump's Truth feed/);
  await assert.rejects(reader(feed([])).posts(), /contract changed/);
  await assert.rejects(reader(feed(Array.from({ length: 201 }, () => item()))).posts(), /contract changed/);
});

test('HTTP failures, a non-feed body and oversized responses cannot turn into an empty page', async () => {
  await assert.rejects(reader(null, { fetchImpl: async () => new Response('busy', { status: 429 }) }).posts(), /HTTP 429/);
  await assert.rejects(reader('<html><body>blocked</body></html>').posts(), /not the Trump's Truth feed/);
  await assert.rejects(reader('x'.repeat(2 * 1024 * 1024 + 1)).posts(), /exceeded 2 MiB/);
  await assert.rejects(reader(null, { fetchImpl: async () => { throw Error('socket hang up'); } }).posts(), /socket hang up/);
});

test('the factory does no I/O and describes one public, read-only, bounded tool', () => {
  const tools = createTools({ fetchImpl: () => assert.fail('eager network') });
  assert.deepEqual(tools.map(t => t.name), ['get_truth_social_posts']);
  for (const t of tools) { assert.equal(t.annotations.readOnlyHint, true); assert.equal(t.annotations.openWorldHint, true); assert.equal(t.inputSchema.additionalProperties, false); }
});
