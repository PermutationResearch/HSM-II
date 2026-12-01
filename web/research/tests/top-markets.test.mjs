// Most-traded prediction markets: Polymarket's own ranking, and Kalshi's ranking built from a scan, cached, served
// stale with its age while it refreshes. Fetch and the clock are faked.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createKalshiRanking, createTopMarkets, polymarketTop } from '../sources/top-markets/top-markets.mjs';
import { selectPlaybook } from '../core/playbooks.mjs';

const json = (body, status = 200) => ({ ok: status === 200, status, json: async () => body });

test('Polymarket: events in its own 24-hour volume order, each with its most traded open market and Yes price', async () => {
  const fetchImpl = async url => { assert.match(url, /order=volume24hr&ascending=false&limit=2/); return json([
    { title: 'Fed decision in December?', volume24hr: 900000, liquidity: 50000, markets: [{ question: 'Hold?', volume24hr: 100, outcomePrices: '["0.2","0.8"]', outcomes: '["Yes","No"]', clobTokenIds: '["1","2"]' }, { question: 'Hike 25?', volume24hr: 800, outcomePrices: '["0.76","0.24"]', outcomes: '["Yes","No"]', clobTokenIds: '["3","4"]' }, { question: 'Closed', closed: true, volume24hr: 9999 }] },
    { title: 'Match winner', volume24hr: 500000, markets: [] }]); };
  const out = await polymarketTop({ limit: 2, fetchImpl, now: () => 1e12 });
  assert.equal(out.unit, 'USD traded in 24 h');
  assert.deepEqual(out.events.map(e => [e.rank, e.title, e.lead?.question, e.lead?.price, e.lead?.token_id]), [[1, 'Fed decision in December?', 'Hike 25?', 0.76, '3'], [2, 'Match winner', undefined, undefined, undefined]]);
});

function kalshiFixture() {
  let clock = 1_800_000_000_000, scans = 0, limited = true;
  const pages = { '': { markets: [
      { event_ticker: 'E1', ticker: 'E1-A', title: 'A?', yes_sub_title: 'A', volume_24h_fp: '300', last_price_dollars: '0.40' },
      { event_ticker: 'E1', ticker: 'E1-B', title: 'B?', yes_sub_title: 'B', volume_24h_fp: '500', last_price_dollars: '0.55' },
      { event_ticker: 'E2', ticker: 'E2-A', title: 'C?', yes_sub_title: 'C', volume_24h_fp: '600', last_price_dollars: '0.10' }], cursor: 'p2' },
    p2: { markets: [{ event_ticker: 'E3', ticker: 'E3-A', title: 'Quiet', volume_24h_fp: '0' }], cursor: '' } };
  const fetchImpl = async url => {
    if (url.includes('/markets?')) {
      if (limited) { limited = false; return json({}, 429); }
      const cursor = /cursor=([^&]+)/.exec(url)?.[1] ?? '';
      if (!cursor) scans += 1;
      assert.match(url, /mve_filter=exclude/, 'parlay combos are excluded');
      return json(pages[cursor]);
    }
    const ticker = /events\/([^?]+)/.exec(url)[1];
    return json({ event: { title: `Event ${ticker}` } });
  };
  const ranking = createKalshiRanking({ fetchImpl, now: () => clock, sleep: async () => {} });
  return { ranking, scans: () => scans, advance: ms => { clock += ms; } };
}

// The hover card is titled by the leading market, so that market's own end date and totals travel with it (2026-11-09).
test('Polymarket: the leading market carries its own end date, volume and liquidity, apart from the event\'s', async () => {
  const fetchImpl = async () => json([{ title: 'Ceasefire continues through...?', volume24hr: 879157, liquidity: 647016, endDate: '2026-12-31T20:29:00Z', markets: [
    { question: 'Ceasefire continues through November 15?', endDate: '2026-11-16T04:59:00Z', volume24hr: 412000.5, liquidity: '131034.87', outcomePrices: '["0.935","0.065"]', outcomes: '["Yes","No"]', clobTokenIds: '["81","82"]' },
    { question: 'Ceasefire continues through December 31?', endDate: '2026-12-31T20:29:00Z', volume24hr: 900, liquidity: '5000', outcomePrices: '["0.5","0.5"]', outcomes: '["Yes","No"]', clobTokenIds: '["83","84"]' }] }]);
  const [event] = (await polymarketTop({ limit: 1, fetchImpl })).events;
  assert.deepEqual([event.end_date, event.volume_24h, event.liquidity], ['2026-12-31T20:29:00Z', 879157, 647016], 'the event keeps its own totals');
  assert.deepEqual([event.lead.question, event.lead.end_date, event.lead.volume_24h, event.lead.liquidity], ['Ceasefire continues through November 15?', '2026-11-16T04:59:00Z', 412000.5, 131034.87], 'the leading market carries its own');
});

test('Kalshi: one full scan, events ranked by summed 24-hour contracts with their most traded market; idle markets ignored', async () => {
  const { ranking, scans } = kalshiFixture();
  const out = await ranking.top({ limit: 5 });
  assert.equal(scans(), 1);
  assert.equal(out.unit, 'contracts traded in 24 h');
  assert.equal(out.scanned_markets, 4);
  assert.equal(out.complete, true);
  assert.deepEqual(out.events.map(e => [e.event_ticker, e.title, e.volume_24h, e.lead.ticker]), [['E1', 'Event E1', 800, 'E1-B'], ['E2', 'Event E2', 600, 'E2-A']]);
});

test('Kalshi: a fresh ranking is reused; a stale one is served with its age while a new scan runs; a very old one is rebuilt first', async () => {
  const { ranking, scans, advance } = kalshiFixture();
  await ranking.top();
  advance(5 * 60_000);
  assert.equal((await ranking.top()).age_seconds, 300);
  assert.equal(scans(), 1, 'fresh for 15 minutes');
  advance(20 * 60_000);
  const stale = await ranking.top();
  assert.equal(stale.age_seconds, 1500, 'served at once, with its age');
  await new Promise(r => setImmediate(r));
  assert.equal(scans(), 2, 'and refreshed in the background');
  advance(3 * 3_600_000);
  const rebuilt = await ranking.top();
  assert.equal(rebuilt.age_seconds, 0, 'too old to serve: the new scan is awaited');
});

test('a "top markets" question uses the prediction-market playbook', () => {
  assert.equal(selectPlaybook('difference between top 10 market on polymarket vs kalshi')?.id, 'polymarket_odds');
  assert.equal(selectPlaybook('What are the most traded markets right now?')?.id, 'polymarket_odds');
});

// Neither venue holds up the other (brief §14): a venue past its deadline is named in `partial` and its read keeps
// going; Polymarket's list is reused for two minutes and served stale, with its age, while a fresh one loads.
function topFixture({ kalshiTop, polymarketDelay = 0, venueDeadlineMs = 40 } = {}) {
  let clock = 1_800_000_000_000, polymarketCalls = 0, fail = false;
  const fetchImpl = async () => { polymarketCalls++; if (fail) return json({}, 503); await new Promise(r => setTimeout(r, polymarketDelay)); return json([{ title: `Event ${polymarketCalls}`, volume24hr: 10, markets: [] }]); };
  const kalshiRanking = { top: kalshiTop || (async () => ({ venue: 'kalshi', events: [] })) };
  const top = createTopMarkets({ fetchImpl, now: () => clock, kalshiRanking, venueDeadlineMs });
  return { top, calls: () => polymarketCalls, advance: ms => { clock += ms; }, failPolymarket: () => { fail = true; } };
}

test('a venue past its deadline is left out and named, and the other venue is answered at once', async () => {
  let kalshiDone = false;
  const { top } = topFixture({ kalshiTop: () => new Promise(r => setTimeout(() => { kalshiDone = true; r({ venue: 'kalshi', events: [] }); }, 200)) });
  const started = Date.now(), out = await top({ venue: 'both', limit: 1 });
  assert.ok(Date.now() - started < 150, 'the slow venue does not hold the answer');
  assert.equal(out.polymarket.events[0].title, 'Event 1');assert.equal(out.kalshi, null);
  assert.deepEqual(out.partial.map(p => p.venue), ['kalshi']);assert.match(out.partial[0].reason, /Kalshi did not answer within 0.04 s; its list is still loading/);
  await new Promise(r => setTimeout(r, 220));assert.equal(kalshiDone, true, 'the slow read is not cancelled, so its cache warms');
});

test('Polymarket\'s list is reused for two minutes, then served stale with its age while a fresh one loads', async () => {
  const f = topFixture();
  await f.top({ venue: 'polymarket', limit: 1 });f.advance(60_000);
  const reused = await f.top({ venue: 'polymarket', limit: 1 });
  assert.equal(f.calls(), 1, 'no second request inside two minutes');assert.equal(reused.polymarket.age_seconds, 60);
  f.advance(120_000);const stale = await f.top({ venue: 'polymarket', limit: 1 });
  assert.equal(stale.polymarket.events[0].title, 'Event 1', 'the stale list answers at once');assert.equal(stale.polymarket.age_seconds, 180);
  await new Promise(r => setTimeout(r, 5));assert.equal(f.calls(), 2, 'a refresh started behind it');
  assert.equal((await f.top({ venue: 'polymarket', limit: 1 })).polymarket.events[0].title, 'Event 2');
});

test('the request fails only when every venue asked for fails', async () => {
  const f = topFixture({ kalshiTop: async () => { throw new Error('Kalshi returned HTTP 503'); } });f.failPolymarket();
  await assert.rejects(f.top({ venue: 'both', limit: 1 }), /Polymarket events returned HTTP 503; Kalshi returned HTTP 503/);
  await assert.rejects(f.top({ venue: 'kalshi', limit: 1 }), /Kalshi returned HTTP 503/);
});
