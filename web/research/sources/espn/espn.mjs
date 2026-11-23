// ESPN public scoreboard: one league's games for one schedule day, with the sportsbook line ESPN shows before a game.
// The endpoint is unofficial and undocumented; every field read here was checked against real responses on
// 2026-11-17 (NBA, NFL, NHL, MLB). Read-only: no account, no key, no orders.
import { createHash } from 'node:crypto';

const BASE = 'https://site.api.espn.com';
const LEAGUES = { nba: 'basketball/nba', nfl: 'football/nfl', nhl: 'hockey/nhl', mlb: 'baseball/mlb' };
const STATES = new Set(['pre', 'in', 'post']);
const MAX_BYTES = 2 * 1024 * 1024, MAX_GAMES = 64;
const NOTE = 'ESPN\'s public site endpoint is unofficial and undocumented: fields can change without notice and no limits or terms are published for it. Odds are one sportsbook\'s line as ESPN displays it before a game, not a consensus; finished games usually carry none. Moneylines and prices are American odds. *_implied_prob is the probability the quoted moneyline implies and includes the book\'s margin, so the two sides sum above 1; *_prob_no_vig divides each by their sum (the proportional method, an assumption). A score is null until a game starts. start_time is UTC; schedule_date is the league\'s schedule day (US Eastern). ESPN labels an NBA or NHL season by the year it ends. The feed carries no observation time: fetched_at is retrieval time.';

const text = value => (typeof value === 'string' && value.trim() ? value.trim() : null);
/** American odds as written by the feed ("+150", "-179", "EVEN"); anything else is missing. */
const american = value => {
  if (typeof value === 'string' && /^even$/i.test(value.trim())) return 100;
  const n = typeof value === 'string' && /^[+-]?\d+$/.test(value.trim()) ? Number(value) : null;
  return n !== null && Math.abs(n) >= 100 && Math.abs(n) <= 100000 ? n : null;
};
/** A line as written by the feed ("+4.5", "-1.5", "o214.5", "u6.5"). */
const line = value => { const m = typeof value === 'string' ? /^[ou]?([+-]?\d+(?:\.\d+)?)$/i.exec(value.trim()) : null; return m ? Number(m[1]) : null; };
const implied = odds => (odds === null ? null : odds > 0 ? 100 / (odds + 100) : -odds / (-odds + 100));
const round = value => (value === null ? null : Math.round(value * 10000) / 10000);
const count = value => (typeof value === 'string' && /^\d+$/.test(value) ? Number(value) : Number.isSafeInteger(value) && value >= 0 ? value : null);

function side(competitor, state) {
  const team = competitor?.team;
  if (!text(team?.id) || !text(team?.abbreviation) || !text(team?.displayName)) throw Error('ESPN game identity is missing or malformed');
  return { team: team.displayName, abbr: team.abbreviation, team_id: team.id, score: state === 'pre' ? null : count(competitor.score),
    record: text(competitor.records?.find?.(r => r?.type === 'total')?.summary), won: state === 'post' && typeof competitor.winner === 'boolean' ? competitor.winner : null };
}

function game(event) {
  const competition = event?.competitions?.[0], sides = competition?.competitors, state = event?.status?.type?.state, start = Date.parse(event?.date);
  if (!text(event?.id) || !/^\d+$/.test(event.id) || !Array.isArray(sides) || sides.length !== 2 || !Number.isFinite(start)) throw Error('ESPN game identity is missing or malformed');
  if (!STATES.has(state)) throw Error('ESPN game state is not pre, in or post; no result accepted');
  const home = sides.find(s => s?.homeAway === 'home'), away = sides.find(s => s?.homeAway === 'away');
  if (!home || !away) throw Error('ESPN game identity is missing or malformed');
  const h = side(home, state), a = side(away, state), book = competition.odds?.[0] ?? null;
  const homeLine = american(book?.moneyline?.home?.close?.odds), awayLine = american(book?.moneyline?.away?.close?.odds);
  const ph = implied(homeLine), pa = implied(awayLine), both = ph !== null && pa !== null;
  return {
    event_id: event.id, name: text(event.name), short_name: text(event.shortName), start_time: new Date(start).toISOString(), state,
    status: text(event.status.type.description), status_detail: text(event.status.type.shortDetail), period: state === 'pre' ? null : count(event.status.period), completed: event.status.type.completed === true,
    home_team: h.team, home_abbr: h.abbr, home_team_id: h.team_id, home_score: h.score, home_record: h.record, home_won: h.won,
    away_team: a.team, away_abbr: a.abbr, away_team_id: a.team_id, away_score: a.score, away_record: a.record, away_won: a.won,
    venue: text(competition.venue?.fullName), city: text(competition.venue?.address?.city), neutral_site: typeof competition.neutralSite === 'boolean' ? competition.neutralSite : null,
    odds_book: text(book?.provider?.name), home_moneyline: homeLine, away_moneyline: awayLine,
    home_moneyline_open: american(book?.moneyline?.home?.open?.odds), away_moneyline_open: american(book?.moneyline?.away?.open?.odds),
    home_spread: line(book?.pointSpread?.home?.close?.line), home_spread_price: american(book?.pointSpread?.home?.close?.odds), away_spread_price: american(book?.pointSpread?.away?.close?.odds),
    total_line: line(book?.total?.over?.close?.line), over_price: american(book?.total?.over?.close?.odds), under_price: american(book?.total?.under?.close?.odds),
    home_implied_prob: round(ph), away_implied_prob: round(pa), home_prob_no_vig: both ? round(ph / (ph + pa)) : null, away_prob_no_vig: both ? round(pa / (ph + pa)) : null,
  };
}

export function createEspn({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  return {
    async scoreboard({ league, date } = {}) {
      if (!Object.hasOwn(LEAGUES, league)) throw Error(`league must be one of ${Object.keys(LEAGUES).join(', ')}`);
      if (date !== undefined) {
        const day = typeof date === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(date) ? Date.parse(`${date}T00:00:00Z`) : NaN;
        if (!Number.isFinite(day) || new Date(day).toISOString().slice(0, 10) !== date || day < Date.parse('2000-01-01') || day > now() + 400 * 86400000) throw Error('date must be a calendar day as YYYY-MM-DD, from 2000 to about a year ahead');
      }
      const url = new URL(`/apis/site/v2/sports/${LEAGUES[league]}/scoreboard`, BASE);
      if (date) url.searchParams.set('dates', date.replaceAll('-', ''));
      const response = await fetchImpl(url, { headers: { accept: 'application/json' }, redirect: 'error', signal: AbortSignal.timeout(12000) });
      if (!response.ok) throw Error(`ESPN returned HTTP ${response.status}`);
      const chunks = []; let bytes = 0;
      for await (const chunk of response.body) { bytes += chunk.length; if (bytes > MAX_BYTES) { await response.body.cancel?.().catch(() => {}); throw Error('ESPN response exceeded 2 MiB; no result accepted'); } chunks.push(chunk); }
      const raw = Buffer.concat(chunks).toString('utf8'), data = JSON.parse(raw), fetched_at = new Date(now()).toISOString();
      if (data?.leagues?.[0]?.slug !== league) throw Error('ESPN returned a different league');
      if (!Array.isArray(data.events) || data.events.length > MAX_GAMES) throw Error('ESPN scoreboard contract changed; no result accepted');
      const rows = data.events.map(game), season = data.leagues[0].season;
      return { kind: 'sports_scoreboard', source: 'ESPN site API (unofficial)', source_url: url.href, fetched_at, observed_at: Math.floor(Date.parse(fetched_at) / 1000), source_as_of: null,
        source_sha256: createHash('sha256').update(raw).digest('hex'), note: NOTE, league, schedule_date: date ?? null, season_year: Number.isSafeInteger(season?.year) ? season.year : null, season_type: text(season?.type?.name),
        week: Number.isSafeInteger(data.week?.number) ? data.week.number : null, rows, games: rows.length, games_with_odds: rows.filter(r => r.odds_book).length, complete: true,
        coverage: date ? 'Every game ESPN lists for this league on this schedule day.' : 'ESPN\'s current slate for this league (for the NFL, the current week); pass date for one day.' };
    },
  };
}

export function createTools(context = {}) {
  const reader = createEspn(context);
  return [{ name: 'get_sports_scoreboard',
    description: 'Read one league\'s games for a schedule day from ESPN (NBA, NFL, NHL, MLB): each game\'s id, UTC start, state (pre, in, post), score, team records and venue, and before a game the one sportsbook line ESPN shows (moneylines, spread, total) with the implied and no-vig win probabilities. Use to see what plays or how a game ended, and as a sportsbook reference beside a Polymarket or Kalshi sports market. Unofficial endpoint. No player stats, injuries, play-by-play or multi-book odds; finished games usually carry no odds.',
    inputSchema: { type: 'object', properties: { league: { type: 'string', enum: Object.keys(LEAGUES) }, date: { type: 'string', pattern: '^\\d{4}-\\d{2}-\\d{2}$', description: 'Schedule day, US Eastern. Omit for ESPN\'s current slate.' } }, required: ['league'], additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: true }, handler: args => reader.scoreboard(args) }];
}
