// Fixtures are cut from real ESPN scoreboard responses read on 2026-11-17 (NBA 2026-11-17, NFL 2026-11-15); the
// values are the provider's. No network and no credentials here.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createEspn, createTools } from './espn.mjs';

const team = (id, abbreviation, displayName) => ({ id, abbreviation, displayName });
const competitor = (homeAway, t, score, total, winner = null) => ({ homeAway, team: t, score, winner, records: [{ type: 'total', summary: total }, { type: 'home', summary: '0-0' }] });
const status = (state, description, shortDetail, period, completed) => ({ clock: 0, period, type: { state, description, shortDetail, completed } });
const draftKings = { provider: { id: '100', name: 'DraftKings' }, details: 'NY -4.5', overUnder: 214.5, spread: 4.5,
  moneyline: { home: { close: { odds: '+150' }, open: { odds: '+128' } }, away: { close: { odds: '-179' }, open: { odds: '-152' } } },
  pointSpread: { home: { close: { line: '+4.5', odds: '-114' } }, away: { close: { line: '-4.5', odds: '-106' } } },
  total: { over: { close: { line: 'o214.5', odds: '-108' } }, under: { close: { line: 'u214.5', odds: '-112' } } } };
const scheduled = { id: '401910002', date: '2026-11-18T00:30Z', name: 'New York Knicks at Toronto Raptors', shortName: 'NY @ TOR', status: status('pre', 'Scheduled', '11/17 - 7:30 PM EST', 0, false),
  competitions: [{ neutralSite: false, venue: { fullName: 'Scotiabank Arena', address: { city: 'Toronto', state: 'ON' } }, odds: [draftKings],
    competitors: [competitor('home', team('28', 'TOR', 'Toronto Raptors'), '0', '5-8'), competitor('away', team('18', 'NY', 'New York Knicks'), '0', '7-6')] }] };
const final = { id: '401873053', date: '2026-11-15T14:30Z', name: 'New England Patriots at Detroit Lions', shortName: 'NE VS DET', status: status('post', 'Final', 'Final', 4, true),
  competitions: [{ venue: { fullName: 'FC Bayern Munich Stadium', address: { city: 'Munich', country: 'Germany' } },
    competitors: [competitor('home', team('8', 'DET', 'Detroit Lions'), '35', '7-2', true), competitor('away', team('17', 'NE', 'New England Patriots'), '10', '5-5', false)] }] };
const board = (league, events, extra = {}) => ({ leagues: [{ slug: league, season: { year: 2027, type: { name: 'Regular Season' } } }], events, ...extra });
const reader = (data, extra = {}) => createEspn({ fetchImpl: async () => Response.json(data), now: () => Date.parse('2026-11-17T20:00:00Z'), ...extra });
const edit = (event, change) => { const copy = structuredClone(event); change(copy, copy.competitions[0]); return copy; };

test('a scheduled game: one bounded request, the book\'s line as written, and provenance without an invented quote time', async () => {
  let request;
  const r = await reader(null, { fetchImpl: async (url, options) => { request = { url, options }; return Response.json(board('nba', [scheduled])); } }).scoreboard({ league: 'nba', date: '2026-11-17' });
  assert.equal(request.url.href, 'https://site.api.espn.com/apis/site/v2/sports/basketball/nba/scoreboard?dates=20261117');
  assert.equal(request.options.redirect, 'error'); assert.ok(request.options.signal);
  const [g] = r.rows;
  assert.deepEqual([g.event_id, g.start_time, g.state, g.status, g.completed], ['401910002', '2026-11-18T00:30:00.000Z', 'pre', 'Scheduled', false]);
  assert.deepEqual([g.home_abbr, g.home_team_id, g.home_record, g.away_abbr, g.away_record, g.venue, g.city, g.neutral_site], ['TOR', '28', '5-8', 'NY', '7-6', 'Scotiabank Arena', 'Toronto', false]);
  assert.deepEqual([g.home_score, g.away_score, g.period, g.home_won], [null, null, null, null], 'the feed writes "0" before tip-off; nothing was measured yet');
  assert.deepEqual([g.odds_book, g.home_moneyline, g.away_moneyline, g.home_moneyline_open, g.away_moneyline_open], ['DraftKings', 150, -179, 128, -152]);
  assert.deepEqual([g.home_spread, g.home_spread_price, g.away_spread_price, g.total_line, g.over_price, g.under_price], [4.5, -114, -106, 214.5, -108, -112]);
  assert.deepEqual([g.home_implied_prob, g.away_implied_prob], [0.4, 0.6416], '100/250 and 179/279: the book\'s margin is inside');
  assert.deepEqual([g.home_prob_no_vig, g.away_prob_no_vig], [0.384, 0.616]);
  assert.deepEqual([r.kind, r.league, r.schedule_date, r.season_year, r.season_type, r.week, r.games, r.games_with_odds, r.complete], ['sports_scoreboard', 'nba', '2026-11-17', 2027, 'Regular Season', null, 1, 1, true]);
  assert.deepEqual([r.source_as_of, r.fetched_at], [null, '2026-11-17T20:00:00.000Z']);
  assert.match(r.source_sha256, /^[a-f0-9]{64}$/); assert.match(r.note, /unofficial and undocumented[\s\S]*includes the book's margin/);
});

test('a finished game: measured scores and the winner, and no odds rather than zeros', async () => {
  const r = await reader(board('nfl', [final], { week: { number: 10 } })).scoreboard({ league: 'nfl', date: '2026-11-15' });
  const [g] = r.rows;
  assert.deepEqual([g.state, g.completed, g.period, g.home_score, g.away_score, g.home_won, g.away_won], ['post', true, 4, 35, 10, true, false]);
  assert.deepEqual([g.odds_book, g.home_moneyline, g.home_spread, g.total_line, g.home_implied_prob, g.home_prob_no_vig, g.neutral_site], [null, null, null, null, null, null, null]);
  assert.deepEqual([r.week, r.games_with_odds], [10, 0]);
});

test('missing or unreadable values stay null; a measured zero and even money survive', async () => {
  const live = edit(scheduled, (e, c) => { e.status = status('in', 'In Progress', 'Q1 9:12', 1, false); c.competitors[0].records = undefined; c.venue = null;
    c.odds[0].moneyline.home.close.odds = 'EVEN'; c.odds[0].moneyline.away.close.odds = 'N/A'; c.odds[0].pointSpread = undefined; c.odds[0].total.over.close.line = 'pick'; c.odds[0].moneyline.home.open = undefined; });
  const [g] = (await reader(board('nba', [live])).scoreboard({ league: 'nba' })).rows;
  assert.deepEqual([g.home_score, g.away_score, g.period], [0, 0, 1], 'in progress, the score is a measurement');
  assert.deepEqual([g.home_record, g.venue, g.city], [null, null, null]);
  assert.deepEqual([g.home_moneyline, g.away_moneyline, g.home_moneyline_open, g.home_spread, g.home_spread_price, g.total_line], [100, null, null, null, null, null]);
  assert.deepEqual([g.home_implied_prob, g.away_implied_prob, g.home_prob_no_vig, g.away_prob_no_vig], [0.5, null, null, null], 'no-vig needs both sides');
});

test('without a date the request names none and the coverage says what ESPN chose', async () => {
  let url;
  const r = await reader(null, { fetchImpl: async u => { url = u; return Response.json(board('nfl', [final])); } }).scoreboard({ league: 'nfl' });
  assert.equal(url.search, ''); assert.equal(r.schedule_date, null); assert.match(r.coverage, /current slate[\s\S]*current week/);
});

test('bad input fails before any network request', async () => {
  let calls = 0; const r = createEspn({ fetchImpl: () => { calls++; throw Error('network must not run'); }, now: () => Date.parse('2026-11-17T20:00:00Z') });
  for (const args of [{}, { league: 'epl' }, { league: 'toString' }, { league: 'nba', date: '20261117' }, { league: 'nba', date: '2026-02-30' }, { league: 'nba', date: '1999-12-31' }, { league: 'nba', date: '2028-06-01' }, { league: 'nba', date: 20261117 }]) await assert.rejects(r.scoreboard(args), JSON.stringify(args));
  assert.equal(calls, 0);
});

test('another league, a changed contract or a malformed game fail; an empty day is an explicit empty slate', async () => {
  await assert.rejects(reader(board('wnba', [scheduled])).scoreboard({ league: 'nba' }), /different league/);
  await assert.rejects(reader({ leagues: [{ slug: 'nba' }], events: {} }).scoreboard({ league: 'nba' }), /contract changed/);
  await assert.rejects(reader(board('nba', Array.from({ length: 65 }, () => scheduled))).scoreboard({ league: 'nba' }), /contract changed/);
  for (const change of [e => { e.id = 'abc'; }, e => { e.date = 'soon'; }, (e, c) => { c.competitors.pop(); }, (e, c) => { c.competitors[1].homeAway = 'home'; }, (e, c) => { c.competitors[0].team.id = ''; }, e => { e.competitions = []; }])
    await assert.rejects(reader(board('nba', [edit(scheduled, change)])).scoreboard({ league: 'nba' }), /identity is missing or malformed/);
  await assert.rejects(reader(board('nba', [edit(scheduled, e => { e.status.type.state = 'delayed'; })])).scoreboard({ league: 'nba' }), /state is not pre, in or post/);
  const empty = await reader(board('mlb', [])).scoreboard({ league: 'mlb', date: '2026-11-17' });
  assert.deepEqual([empty.rows, empty.games, empty.games_with_odds], [[], 0, 0]);
});

test('HTTP failures, malformed JSON and oversized responses cannot turn into an empty slate', async () => {
  await assert.rejects(reader(null, { fetchImpl: async () => new Response('busy', { status: 429 }) }).scoreboard({ league: 'nba' }), /HTTP 429/);
  await assert.rejects(reader(null, { fetchImpl: async () => new Response('{"code":400}', { status: 400 }) }).scoreboard({ league: 'nba', date: '2026-11-17' }), /HTTP 400/);
  await assert.rejects(reader(null, { fetchImpl: async () => new Response('not json') }).scoreboard({ league: 'nba' }));
  await assert.rejects(reader(null, { fetchImpl: async () => new Response('x'.repeat(2 * 1024 * 1024 + 1)) }).scoreboard({ league: 'nba' }), /exceeded 2 MiB/);
  await assert.rejects(reader(null, { fetchImpl: async () => { throw Error('socket hang up'); } }).scoreboard({ league: 'nba' }), /socket hang up/);
});

test('the factory does no I/O and describes one public, read-only, bounded tool', () => {
  const tools = createTools({ fetchImpl: () => assert.fail('eager network') });
  assert.deepEqual(tools.map(t => t.name), ['get_sports_scoreboard']);
  for (const t of tools) { assert.equal(t.annotations.readOnlyHint, true); assert.equal(t.annotations.openWorldHint, true); assert.equal(t.inputSchema.additionalProperties, false); assert.deepEqual(t.inputSchema.properties.league.enum, ['nba', 'nfl', 'nhl', 'mlb']); }
});
