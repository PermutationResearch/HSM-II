// The feed structure is Yahoo's real one (read 2026-11-17, including the empty channel an unknown symbol gets); the
// headlines here are invented. No network and no credentials.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createYahooHeadlines, createTools } from './yahoo-headlines.mjs';

const item = ({ title = 'Example Corp reports quarterly results', link = 'https://finance.yahoo.com/news/example-123.html', at = 'Tue, 17 Nov 2026 19:34:24 +0000', desc = 'A one-line summary of the story.', guid = '0d2d77b8-c827-4b19-a006-29fbe6538957' } = {}) =>
  `<item><description>${desc}</description><guid isPermaLink="false">${guid}</guid><link>${link}</link><pubDate>${at}</pubDate><title>${title}</title></item>`;
const feed = (symbol, items, build = '') => `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><rss version="2.0"><channel><copyright>Copyright (c) 2026 Yahoo Inc. All rights reserved.</copyright><description>Latest Financial News for ${symbol}</description>${build ? `<lastBuildDate>${build}</lastBuildDate>` : ''}<link>http://finance.yahoo.com/q/h?s=${symbol}</link><title>Yahoo! Finance: ${symbol} News</title>${items.join('')}</channel></rss>`;
const reader = (xml, extra = {}) => createYahooHeadlines({ fetchImpl: async () => new Response(xml), now: () => Date.parse('2026-11-17T22:20:00Z'), ...extra });
const earlier = item({ title: 'AT&amp;T and Example Corp sign a deal', link: 'https://www.thestreet.com/technology/example', at: 'Tue, 17 Nov 2026 18:20:02 +0000', desc: '', guid: 'b1' });

test('headlines come newest first with the publisher\'s site, decoded text and no invented feed time', async () => {
  let request;
  const r = await reader(null, { fetchImpl: async (url, options) => { request = { url, options }; return new Response(feed('AAPL', [earlier, item()])); } }).headlines({ symbol: 'AAPL' });
  assert.equal(request.url.href, 'https://feeds.finance.yahoo.com/rss/2.0/headline?s=AAPL&region=US&lang=en-US'); assert.equal(request.options.redirect, 'error'); assert.ok(request.options.signal);
  assert.deepEqual(r.rows[0], { headline: 'Example Corp reports quarterly results', summary: 'A one-line summary of the story.', published_at: '2026-11-17T19:34:24.000Z', url: 'https://finance.yahoo.com/news/example-123.html', publisher_host: 'finance.yahoo.com', id: '0d2d77b8-c827-4b19-a006-29fbe6538957' });
  assert.deepEqual([r.rows[1].headline, r.rows[1].summary, r.rows[1].publisher_host], ['AT&T and Example Corp sign a deal', null, 'www.thestreet.com'], 'a missing summary is null');
  assert.deepEqual([r.kind, r.symbol, r.returned, r.in_feed, r.partial, r.newest_in_feed, r.oldest_in_feed, r.source_as_of, r.fetched_at], ['ticker_headlines', 'AAPL', 2, 2, false, '2026-11-17T19:34:24.000Z', '2026-11-17T18:20:02.000Z', null, '2026-11-17T22:20:00.000Z']);
  assert.match(r.source_sha256, /^[a-f0-9]{64}$/); assert.match(r.note, /untrusted content[\s\S]*No sentiment/);
});

test('a limit below the feed says so, and a build time is reported when the feed gives one', async () => {
  const r = await reader(feed('MSFT', [item(), earlier], 'Tue, 17 Nov 2026 22:21:31 +0000')).headlines({ symbol: 'MSFT', limit: 1 });
  assert.deepEqual([r.returned, r.in_feed, r.partial, r.source_as_of], [1, 2, true, '2026-11-17T22:21:31.000Z']);
});

test('an unknown symbol is refused, not reported as a quiet news day; a known symbol with no items is an explicit empty page', async () => {
  const unknown = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><rss version="2.0"><channel><description>Latest Financial News for </description><lastBuildDate>Tue, 17 Nov 2026 22:21:31 +0000</lastBuildDate><link>http://finance.yahoo.com/q/h?s=</link><title>Yahoo! Finance:  News</title></channel></rss>';
  await assert.rejects(reader(unknown).headlines({ symbol: 'ZZZZQQ' }), /no headline feed for this symbol/);
  await assert.rejects(reader(feed('MSFT', [item()])).headlines({ symbol: 'AAPL' }), /no headline feed for this symbol, or returned another symbol's/);
  const empty = await reader(feed('AAPL', [])).headlines({ symbol: 'AAPL' });
  assert.deepEqual([empty.rows, empty.in_feed, empty.newest_in_feed], [[], 0, null]);
});

test('bad input fails before any network request', async () => {
  let calls = 0; const r = createYahooHeadlines({ fetchImpl: () => { calls++; throw Error('network must not run'); } });
  for (const args of [{}, { symbol: 'aapl' }, { symbol: 'BTC/USD' }, { symbol: 'A&B' }, { symbol: 'TOOLONGSYMBOL' }, { symbol: 9 }, { symbol: 'AAPL', limit: 0 }, { symbol: 'AAPL', limit: 31 }]) await assert.rejects(r.headlines(args), JSON.stringify(args));
  assert.equal(calls, 0);
});

test('an item without a title, a secure link or a readable time is refused, as is an oversized feed', async () => {
  for (const bad of [item({ title: '' }), item({ link: 'http://finance.yahoo.com/news/x' }), item({ link: 'not a link' }), item({ at: 'soon' })]) await assert.rejects(reader(feed('AAPL', [bad])).headlines({ symbol: 'AAPL' }), /missing its title, link or time/);
  await assert.rejects(reader(feed('AAPL', Array.from({ length: 101 }, () => item()))).headlines({ symbol: 'AAPL' }), /contract changed/);
});

test('HTTP failures, a non-feed body and oversized responses cannot turn into an empty page', async () => {
  await assert.rejects(reader(null, { fetchImpl: async () => new Response('gone', { status: 404 }) }).headlines({ symbol: 'AAPL' }), /HTTP 404/);
  await assert.rejects(reader('<!DOCTYPE html><html><title>Yahoo</title></html>').headlines({ symbol: 'AAPL' }), /not an RSS feed/);
  await assert.rejects(reader('x'.repeat(1024 * 1024 + 1)).headlines({ symbol: 'AAPL' }), /exceeded 1 MiB/);
  await assert.rejects(reader(null, { fetchImpl: async () => { throw Error('socket hang up'); } }).headlines({ symbol: 'AAPL' }), /socket hang up/);
});

test('the factory does no I/O and describes one public, read-only, bounded tool', () => {
  const tools = createTools({ fetchImpl: () => assert.fail('eager network') });
  assert.deepEqual(tools.map(t => t.name), ['get_ticker_headlines']);
  for (const t of tools) { assert.equal(t.annotations.readOnlyHint, true); assert.equal(t.annotations.openWorldHint, true); assert.equal(t.inputSchema.additionalProperties, false); assert.deepEqual(t.inputSchema.required, ['symbol']); }
});
