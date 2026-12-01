// The feed structure, time formats and reason codes are Nasdaq Trader's real ones (read 2026-11-17); the issue names
// here are placeholders. No network and no credentials.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createNasdaqHalts, createTools, easternToUtc } from './nasdaq-halts.mjs';

const item = ({ symbol = 'CPOP', date = '11/17/2026', time = '14:55:07.160', code = 'LUDP', price = '', rdate = '11/17/2026', rq = '14:55:07', rt = '15:00:07', market = 'NASDAQ', name = 'Example Group Cl A' } = {}) =>
  `<item><title>${symbol}</title><pubDate>Tue, 17 Nov 2026 05:00:00 GMT</pubDate><ndaq:HaltDate>${date}</ndaq:HaltDate><ndaq:HaltTime>${time}</ndaq:HaltTime><ndaq:IssueSymbol>${symbol}</ndaq:IssueSymbol><ndaq:IssueName>${name}</ndaq:IssueName><ndaq:Market>${market}</ndaq:Market><ndaq:ReasonCode>${code}</ndaq:ReasonCode><ndaq:PauseThresholdPrice>${price}</ndaq:PauseThresholdPrice><ndaq:ResumptionDate>${rdate}</ndaq:ResumptionDate><ndaq:ResumptionQuoteTime>${rq}</ndaq:ResumptionQuoteTime><ndaq:ResumptionTradeTime>${rt}</ndaq:ResumptionTradeTime><description><![CDATA[<table><tr><th>Halt Date</th></tr><tr><td>${date}</td></tr></table>]]></description></item>`;
const feed = (items, { n = items.length, title = 'NASDAQTrader.com' } = {}) => `﻿<?xml version="1.0" encoding="utf-8"?><rss version="2.0" xmlns:ndaq="http://www.nasdaqtrader.com/"><channel><title>${title}</title><link>http://www.nasdaqtrader.com</link><description>NASDAQ Trade Halts</description><pubDate>Tue, 17 Nov 2026 22:20:04 GMT</pubDate><ttl>1</ttl><ndaq:numItems>${n}</ndaq:numItems>${items.join('')}</channel></rss>`;
const NOW = Date.parse('2026-11-17T19:58:00Z');
const reader = (xml, extra = {}) => createNasdaqHalts({ fetchImpl: async () => new Response(xml), now: () => NOW, ...extra });
const open = item({ symbol: 'NDRA', time: '12:21:28.183', code: 'T1', rdate: '', rq: '', rt: '' });
const stale = item({ symbol: 'OLDX', date: '06/11/2026', time: '10:00:00', code: 'H10', rdate: '', rq: '', rt: '', market: 'NYSE' });

test('Eastern wall times become UTC in winter and in summer; an impossible date or time is missing', () => {
  assert.equal(easternToUtc('11/17/2026', '14:55:07.160'), '2026-11-17T19:55:07.160Z', 'EST is five hours behind');
  assert.equal(easternToUtc('06/11/2026', '10:00:00'), '2026-06-11T14:00:00.000Z', 'EDT is four hours behind');
  for (const [d, t] of [['02/30/2026', '10:00:00'], ['13/05/2026', '10:00:00'], ['11/17/2026', '25:00:00'], ['11/17/2026', ''], ['', '10:00:00'], ['2026-11-17', '10:00:00']]) assert.equal(easternToUtc(d, t), null, `${d} ${t}`);
});

test('the list comes newest halt first with Nasdaq\'s code names, both resumption times and a status against retrieval time', async () => {
  let request;
  const r = await reader(null, { fetchImpl: async (url, options) => { request = { url, options }; return new Response(feed([stale, item(), open])); } }).halts();
  assert.equal(request.url.href, 'https://www.nasdaqtrader.com/rss.aspx?feed=tradehalts'); assert.equal(request.options.redirect, 'error'); assert.ok(request.options.signal);
  assert.deepEqual(r.rows.map(h => [h.symbol, h.status]), [['CPOP', 'resumption_scheduled'], ['NDRA', 'halted'], ['OLDX', 'halted']], 'retrieved at 19:58Z, before the 20:00:07Z trade resumption');
  assert.deepEqual(r.rows[0], { symbol: 'CPOP', name: 'Example Group Cl A', market: 'NASDAQ', reason_code: 'LUDP', reason: 'Volatility Trading Pause', halted_at: '2026-11-17T19:55:07.160Z', halt_date: '2026-11-17', halt_time_et: '14:55:07.160',
    pause_threshold_price: null, resumption_quote_at: '2026-11-17T19:55:07.000Z', resumption_trade_at: '2026-11-17T20:00:07.000Z', status: 'resumption_scheduled' });
  assert.deepEqual([r.rows[1].reason, r.rows[1].resumption_trade_at, r.rows[2].reason, r.rows[2].halted_at], ['Halt - News Pending', null, 'Halt - SEC Trading Suspension', '2026-06-11T14:00:00.000Z']);
  assert.deepEqual([r.kind, r.listed, r.returned, r.matched, r.halted_now, r.partial, r.source_as_of, r.fetched_at], ['trading_halts', 3, 3, 3, 2, false, '2026-11-17T22:20:04.000Z', '2026-11-17T19:58:00.000Z']);
  assert.match(r.source_sha256, /^[a-f0-9]{64}$/); assert.match(r.note, /not a history[\s\S]*US Eastern and converted to UTC/);
  const later = await reader(feed([item()]), { now: () => Date.parse('2026-11-17T20:01:00Z') }).halts();
  assert.equal(later.rows[0].status, 'resumed');
});

test('symbol and active_only filter the list; a limit below the matches says so', async () => {
  const xml = feed([item(), open, stale, item({ symbol: 'DONE', time: '09:40:00.001', rq: '09:45:00', rt: '09:50:00' })]);
  assert.deepEqual((await reader(xml).halts({ symbol: 'NDRA' })).rows.map(h => h.symbol), ['NDRA']);
  const active = await reader(xml).halts({ active_only: true, limit: 2 });
  assert.deepEqual([active.rows.map(h => h.symbol), active.matched, active.partial, active.listed], [['CPOP', 'NDRA'], 3, true, 4]);
  const none = await reader(xml).halts({ symbol: 'AAPL' });
  assert.deepEqual([none.rows, none.matched, none.listed], [[], 0, 4], 'not on the list is an answer, with the list size beside it');
});

test('an unknown or absent code, a blank name and a blank threshold stay null; a published threshold is a number', async () => {
  const r = await reader(feed([item({ code: 'ZZ9', name: '', price: '12.5' }), item({ symbol: 'NOCD', time: '09:31:00', code: '', rq: '09:36:00', rt: '09:41:00' })])).halts();
  assert.deepEqual([r.rows[0].reason_code, r.rows[0].reason, r.rows[0].name, r.rows[0].pause_threshold_price], ['ZZ9', null, null, 12.5]);
  assert.deepEqual([r.rows[1].reason_code, r.rows[1].reason, r.rows[1].pause_threshold_price], [null, null, null]);
  const odd = await reader(feed([item({ code: 'toString' })])).halts();
  assert.equal(odd.rows[0].reason, null);
});

test('bad input fails before any network request', async () => {
  let calls = 0; const r = createNasdaqHalts({ fetchImpl: () => { calls++; throw Error('network must not run'); } });
  for (const args of [{ symbol: 'aapl' }, { symbol: '' }, { symbol: 'TOOLONGSYMBOL' }, { symbol: 7 }, { active_only: 'yes' }, { limit: 0 }, { limit: 101 }, { limit: 1.5 }]) await assert.rejects(r.halts(args), JSON.stringify(args));
  assert.equal(calls, 0);
});

test('a count that disagrees, another feed or a malformed halt are refused; a published empty list is an explicit empty list', async () => {
  await assert.rejects(reader(feed([item()], { n: 2 })).halts(), /contract changed/);
  await assert.rejects(reader(feed([item()], { title: 'Some Other Feed' })).halts(), /not the Nasdaq Trader halts feed/);
  for (const bad of [item({ symbol: '' }), item({ symbol: 'lower' }), item({ time: 'noon' }), item({ date: '17/11/2026' })]) await assert.rejects(reader(feed([bad])).halts(), /identity is missing or malformed/);
  const empty = await reader(feed([])).halts();
  assert.deepEqual([empty.rows, empty.listed, empty.halted_now], [[], 0, 0]);
});

test('HTTP failures, a non-feed body and oversized responses cannot turn into an empty list', async () => {
  await assert.rejects(reader(null, { fetchImpl: async () => new Response('busy', { status: 503 }) }).halts(), /HTTP 503/);
  await assert.rejects(reader('<html><body>maintenance</body></html>').halts(), /not the Nasdaq Trader halts feed/);
  await assert.rejects(reader('x'.repeat(2 * 1024 * 1024 + 1)).halts(), /exceeded 2 MiB/);
  await assert.rejects(reader(null, { fetchImpl: async () => { throw Error('socket hang up'); } }).halts(), /socket hang up/);
});

test('the factory does no I/O and describes one public, read-only, bounded tool', () => {
  const tools = createTools({ fetchImpl: () => assert.fail('eager network') });
  assert.deepEqual(tools.map(t => t.name), ['get_trading_halts']);
  for (const t of tools) { assert.equal(t.annotations.readOnlyHint, true); assert.equal(t.annotations.openWorldHint, true); assert.equal(t.inputSchema.additionalProperties, false); }
});
