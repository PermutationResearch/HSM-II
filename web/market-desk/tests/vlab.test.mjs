// V-Lab volatility through its MCP (owner, 2026-11-12): the server signs in once and refreshes by itself, the client is
// pinned to one server version and fails loudly on another or on a changed response, and get_volatility reads the
// day's cached ev_ row, calling V-Lab only on a miss. A fake V-Lab serves OAuth and MCP; no network.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, statSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { createVlabAuth, createVlabMcp, createVolatility } from '../research/vlab.mjs';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';

const REDIRECT = 'http://127.0.0.1:4318/vlab/callback';
function fakeVlab({ version = '0.13.0', brokenSeries = false, series = null } = {}) {
  const log = [], json = (body, status = 200, headers = {}) => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json', ...headers } });
  let challenge = null, issued = 0;
  const fetchImpl = async (url, init = {}) => {
    const u = new URL(url), body = init.body ? String(init.body) : '';
    log.push(u.pathname);
    if (u.pathname === '/register') return json({ client_id: 'client-1' });
    if (u.pathname === '/token') {
      const f = new URLSearchParams(body);
      if (f.get('grant_type') === 'authorization_code') {
        assert.equal(createHash('sha256').update(f.get('code_verifier')).digest('base64url'), challenge, 'PKCE verifier matches the challenge');
        return json({ access_token: `at-${++issued}`, refresh_token: 'rt-1', expires_in: 3600 });
      }
      assert.equal(f.get('refresh_token'), 'rt-1');
      return json({ access_token: `at-${++issued}`, expires_in: 3600 });
    }
    if (u.pathname === '/mcp') {
      const m = JSON.parse(body);
      if (m.method === 'initialize') return json({ jsonrpc: '2.0', id: m.id, result: { serverInfo: { name: 'vlab', version } } }, 200, { 'mcp-session-id': 's1' });
      if (m.method === 'notifications/initialized') return new Response(null, { status: 202 });
      // Shapes as V-Lab 0.13.0 serves them (captured live 2026-11-12, values made up).
      if (m.params.name === 'search.assets') { const t = m.params.arguments.ticker; log.push(`search:${t}`); const results = { AAPL: [{ ticker: 'AAPL:US', asset_class: 'Equities', analyses: { 'Volatility Analysis': { model: ['GJR-GARCH', 'APMEM'] } } }], SEZL: [{ ticker: 'SEZL:US', asset_class: 'Equities', analyses: { 'Volatility Analysis': { model: ['GJR-GARCH'] } } }], ANT: [{ ticker: 'ANT:CN', asset_class: 'Equities' }] }[t] ?? []; return json({ jsonrpc: '2.0', id: m.id, result: { content: [{ type: 'text', text: JSON.stringify({ results }) }] } }); }
      if (m.params.name?.startsWith('volatility.')) log.push(`${m.params.name}:${m.params.arguments.ticker}:${m.params.arguments.model ?? ''}`);
      const { name } = m.params, data = name === 'volatility.get' ? { ticker: 'AAPL:US', model: 'GJR-GARCH', analysis_memo: 'VOL.AAPL:US-R.GJR-GARCH', result_date: series?.result_date ?? '2026-11-10', data: brokenSeries ? { date: ['2026-11-11'] } : series?.data ?? { date: ['2026-11-09', '2026-11-10', '2026-11-11'], volatility: [0.20, 0.21, 0.22], type: ['historical', 'historical', 'forecast'] }, unit: 'decimal' }
        : name === 'volatility.params' ? { params: { omega: { estimate: 0.04, std_error: 0.01 }, alpha: { estimate: 0.03, std_error: 0.0075 }, gamma: { estimate: 0.06, std_error: 0.02 }, beta: { estimate: 0.94, std_error: 0.005 } }, persistence: 0.998, half_life: 354 }
        : name === 'volatility.forecast' ? series?.forecast ?? { current_vol: 0.22, forecast: { horizon: [1, 5, 22], vol: [0.22, 0.23, 0.24] } } : { citation: 'V-Lab, NYU Stern' };
      return json({ jsonrpc: '2.0', id: m.id, result: { content: [{ type: 'text', text: JSON.stringify(data) }] } });
    }
    return json({ error: 'not found' }, 404);
  };
  return { fetchImpl, log, setChallenge: c => { challenge = c; } };
}
async function signedIn(home, v, clock) {
  const auth = createVlabAuth({ home, redirectUri: REDIRECT, fetchImpl: v.fetchImpl, now: () => clock.t });
  const url = new URL(await auth.signInUrl());
  v.setChallenge(url.searchParams.get('code_challenge'));
  await auth.callback({ state: url.searchParams.get('state'), code: 'code-1' });
  return auth;
}

test('sign-in registers once, uses PKCE and a single-use state, stores tokens privately, and refreshes', async () => {
  const home = mkdtempSync(join(tmpdir(), 'vlab-auth-')), v = fakeVlab(), clock = { t: Date.parse('2026-11-12T12:00:00Z') };
  try {
    const auth = createVlabAuth({ home, redirectUri: REDIRECT, fetchImpl: v.fetchImpl, now: () => clock.t });
    const url = new URL(await auth.signInUrl());
    assert.equal(url.origin + url.pathname, 'https://vlab.stern.nyu.edu/authorize');
    assert.equal(url.searchParams.get('code_challenge_method'), 'S256');
    assert.equal(url.searchParams.get('redirect_uri'), REDIRECT, 'the callback carries no workspace secret');
    await assert.rejects(auth.callback({ state: 'forged', code: 'x' }), /unknown or expired/);
    v.setChallenge(url.searchParams.get('code_challenge'));
    await auth.callback({ state: url.searchParams.get('state'), code: 'code-1' });
    await assert.rejects(auth.callback({ state: url.searchParams.get('state'), code: 'code-1' }), /unknown or expired/, 'a state is single use');
    assert.equal(statSync(join(home, 'vlab-auth.json')).mode & 0o777, 0o600);
    assert.equal(await auth.token(), 'at-1');
    clock.t += 3600_000;
    assert.equal(await auth.token(), 'at-2', 'an expiring token refreshes by itself');
    await auth.signInUrl();
    assert.equal(v.log.filter(p => p === '/register').length, 1, 'the client registers once');
  } finally { rmSync(home, { recursive: true, force: true }); }
});

test('a server outside the pinned version is refused loudly', async () => {
  const home = mkdtempSync(join(tmpdir(), 'vlab-pin-')), v = fakeVlab({ version: '0.14.0' }), clock = { t: Date.now() };
  try {
    const mcp = createVlabMcp({ auth: await signedIn(home, v, clock), fetchImpl: v.fetchImpl });
    await assert.rejects(mcp.call('volatility.get', { ticker: 'AAPL:US' }), /version 0\.14\.0; this desk is pinned to 0\.13\.x/);
  } finally { rmSync(home, { recursive: true, force: true }); }
});

test('get_volatility stores the day as an ev_ row, reads it from cache the same day, and never reads ahead', async () => {
  const home = mkdtempSync(join(tmpdir(), 'vlab-cache-')), v = fakeVlab(), clock = { t: Date.parse('2026-11-12T13:00:00Z') };
  const evidence = createEvidenceStore({ home });
  try {
    const mcp = createVlabMcp({ auth: await signedIn(home, v, clock), fetchImpl: v.fetchImpl });
    const vol = createVolatility({ mcp, evidence, home, now: () => clock.t, tracked: [{ ticker: 'AAPL:US' }] });
    const first = await vol.tool.handler({ ticker: 'AAPL:US' });
    assert.match(first.evidence_id, /^ev_[0-9a-f]{16}$/);
    assert.equal(first.cached, false);
    assert.equal(first.as_of, '2026-11-11', 'as of V-Lab\'s newest daily value');
    assert.equal(first.params_as_of, '2026-11-10', 'the last refit');
    assert.deepEqual(first.latest_fitted, { date: '2026-11-10', volatility: 0.21, type: 'historical' });
    assert.deepEqual(first.next_forecasts, [{ date: '2026-11-11', volatility: 0.22, type: 'forecast' }]);
    assert.deepEqual(first.recent.at(-1), { date: '2026-11-11', volatility: 0.22, type: 'daily_since_refit' }, 'recent history ends at now, not at the refit day (2026-11-13 review)');
    assert.deepEqual(first.params.gamma, { estimate: 0.06, std_error: 0.02, t_stat: 3 });
    assert.equal(first.half_life_days, 354);
    assert.deepEqual(first.forecast.vol, [0.22, 0.23, 0.24]);
    assert.equal(first.credit, 'V-Lab, NYU Stern');
    const calls = v.log.filter(p => p === '/mcp').length;
    const again = await vol.tool.handler({ ticker: 'AAPL:US' });
    assert.equal(again.cached, true);
    assert.equal(again.evidence_id, first.evidence_id);
    assert.equal(v.log.filter(p => p === '/mcp').length, calls, 'a cached read makes no V-Lab call');
    clock.t += 86_400_000;
    const replay = await vol.read({ ticker: 'AAPL:US' }, { asOf: Date.parse('2026-11-12T20:00:00Z') - 3 * 86_400_000 }).catch(e => e);
    assert.match(String(replay.message), /No V-Lab row for AAPL:US on or before 2026-11-09/, 'a replay before the first row does not read ahead');
    const daily = await vol.daily();
    assert.equal(daily.fetched, 1, 'a new day fetches again');
    vol.close();
  } finally { evidence.close(); rmSync(home, { recursive: true, force: true }); }
});

test('a changed response shape is refused, not read loosely', async () => {
  const home = mkdtempSync(join(tmpdir(), 'vlab-shape-')), v = fakeVlab({ brokenSeries: true }), clock = { t: Date.now() };
  const evidence = createEvidenceStore({ home });
  try {
    const mcp = createVlabMcp({ auth: await signedIn(home, v, clock), fetchImpl: v.fetchImpl });
    const vol = createVolatility({ mcp, evidence, home, now: () => clock.t });
    await assert.rejects(vol.tool.handler({ ticker: 'AAPL:US' }), /volatility\.get response format changed/);
    vol.close();
  } finally { evidence.close(); rmSync(home, { recursive: true, force: true }); }
});

// Live, 2026-11-12: the equities group loaded without get_volatility, because the agent offers only tools it permits;
// new read tools register in READ_TOOLS. The agent now offers it and runs it.
test('the agent offers get_volatility once the equities group is loaded', async () => {
  const { runAgentTurn } = await import('../../research/core/local-research-agent.mjs');
  const seen = [];
  const tool = { name: 'get_volatility', description: 'V-Lab.', inputSchema: { type: 'object', properties: { ticker: { type: 'string' } }, required: ['ticker'] }, handler: () => ({ kind: 'vlab_volatility', as_of: '2026-11-06' }) };
  let step = 0;
  await runAgentTurn({ question: 'What is the V-Lab volatility of AAPL:US?', tools: [tool], emit: () => {}, modelCall: async input => { seen.push(input); return step++ === 0 ? { content: '', tool_calls: [{ function: { name: 'load_tools', arguments: { groups: ['equities'] } } }] } : { content: 'done' }; } });
  assert.ok(seen.slice(1).some(i => (i.tools || []).some(t => (t.function?.name ?? t.name) === 'get_volatility')), 'offered after the load');
});

// Owner, 2026-11-12: track THELMA's targets and Hyperliquid's stock perps together. Each symbol is matched once to its
// V-Lab listing (SYM:US) and kept a week; GJR-GARCH runs for each match and APMEM where V-Lab fits it; one name a second.
test('the daily pull resolves the universe to V-Lab, adds APMEM where fitted, paces, and skips names V-Lab lacks', async () => {
  const home = mkdtempSync(join(tmpdir(), 'vlab-universe-')), v = fakeVlab(), clock = { t: Date.parse('2026-11-12T13:00:00Z') }, evidence = createEvidenceStore({ home }), slept = [];
  try {
    const mcp = createVlabMcp({ auth: await signedIn(home, v, clock), fetchImpl: v.fetchImpl });
    const vol = createVolatility({ mcp, evidence, home, now: () => clock.t, universe: async () => ({ symbols: ['AAPL', 'SEZL', 'ANT'], errors: [] }), sleep: async ms => { slept.push(ms); }, gapMs: 1000 });
    const r = await vol.daily();
    assert.deepEqual({ universe: r.universe, unmatched: r.unmatched, rows: r.rows, fetched: r.fetched, errors: r.error_count }, { universe: 3, unmatched: 1, rows: 3, fetched: 3, errors: 0 }, 'ANT has no :US listing; AAPL gets GJR-GARCH and APMEM, SEZL GJR-GARCH');
    assert.ok(v.log.includes('volatility.get:AAPL:US:APMEM') && v.log.includes('volatility.get:SEZL:US:GJR-GARCH') && !v.log.some(l => l.includes('SEZL:US:APMEM')));
    assert.ok(slept.length >= 6 && slept.every(ms => ms === 1000), 'one second between V-Lab lookups and fetches');
    const searches = v.log.filter(l => l.startsWith('search:')).length;
    clock.t += 86_400_000;
    await vol.daily();
    assert.equal(v.log.filter(l => l.startsWith('search:')).length, searches, 'the V-Lab match is kept for a week');
    vol.close();
  } finally { evidence.close(); rmSync(home, { recursive: true, force: true }); }
});

// Owner, 2026-11-12: "find a better solution to V-Lab APMEM data extraction". The MCP serves no range series, but the
// forecast curve follows from the fitted parameters. Real values from VOL.AAPL:US-HL.APMEM (fit 2026-11-06).
test('the stored APMEM parameters reproduce V-Lab\'s own forecast curve, and a wrong delta does not', async () => {
  const { reproduceForecast } = await import('../research/vlab.mjs');
  const row = { model: 'APMEM', persistence: 0.956542,
    params: { omega: { estimate: 0.06635259370520503 }, alpha: { estimate: 0.20395147817418557 }, gamma: { estimate: 0.0972352863643039 }, beta: { estimate: 0.7910264576009874 }, delta: { estimate: 1.1735861713796143 } },
    forecast: { current_vol: 0.3078, horizon_days: [1, 5, 22, 126, 252], vol: [0.3078, 0.30131, 0.280719, 0.243243, 0.235612] } };
  const ok = reproduceForecast(row);
  assert.equal(ok.status, 'reproduced', JSON.stringify(ok));
  assert.ok(ok.max_error <= 5e-5);
  assert.equal(reproduceForecast({ ...row, params: { ...row.params, delta: { estimate: 2 } } }).status, 'mismatch');
  assert.equal(reproduceForecast({ ...row, model: 'EGARCH' }).status, 'not_checked');
});

// First live pull, 2026-11-13: 10 of 256 rows reported persistence 1 (boundary fits) and V-Lab's curve for them does not
// follow the recursion. They are not checked, rather than marked unverified. Real values from VOL.USAR:US-R.GJR-GARCH.
test('a boundary fit at persistence 1 is not checked rather than marked a mismatch', async () => {
  const { reproduceForecast } = await import('../research/vlab.mjs');
  const r = reproduceForecast({ model: 'GJR-GARCH', persistence: 1, params: { omega: { estimate: 0.05 }, alpha: { estimate: 0.1 }, gamma: { estimate: 0.1 }, beta: { estimate: 0.85 } },
    forecast: { current_vol: 1.0784, horizon_days: [1, 5, 22, 126, 252], vol: [1.0784, 1.078321, 1.077984, 1.075931, 1.073457] } });
  assert.equal(r.status, 'not_checked');
  assert.match(r.reason, /unit bound/);
});

// Owner, 2026-11-12: "people won't write What is Apple's V-Lab APMEM volatility". A plain symbol works, the model is
// chosen (APMEM where V-Lab fits it), and the answer is plain: volatility in percent and the expected move in % and $.
test('a plain symbol picks the best model and answers in plain terms', async () => {
  const home = mkdtempSync(join(tmpdir(), 'vlab-plain-')), v = fakeVlab(), clock = { t: Date.parse('2026-11-12T13:00:00Z') }, evidence = createEvidenceStore({ home });
  try {
    const mcp = createVlabMcp({ auth: await signedIn(home, v, clock), fetchImpl: v.fetchImpl });
    const vol = createVolatility({ mcp, evidence, home, now: () => clock.t, price: async s => (s === 'AAPL' ? 200 : null) });
    const r = await vol.tool.handler({ symbol: 'aapl' });
    assert.ok(v.log.includes('volatility.get:AAPL:US:APMEM'), 'APMEM is chosen where V-Lab fits it');
    assert.equal(r.volatility_pct, 22, 'the newest daily value');
    assert.deepEqual(r.expected_move_pct, { day: 1.39, week: 3.24, month: 7.09 }, 'forecast vol x sqrt(h/252), in percent');
    assert.equal(r.forecast.month_horizon_days, 22, 'a published 22-day point keeps its horizon');
    assert.equal(r.expected_move_horizons.month, 22);
    assert.deepEqual(r.expected_move_usd, { day: 2.78, week: 6.48, month: 14.18 });
    assert.equal((await vol.context('AAPL')).expected_move_month_pct, 7.09);
    vol.close();
  } finally { evidence.close(); rmSync(home, { recursive: true, force: true }); }
});

// 2026-11-12: V-Lab refits parameters about weekly (result_date) and filters volatility forward every day with them. The
// points after result_date (typed 'forecast') are those daily values, and volatility.forecast's current_vol is the
// newest. "Volatility now" read from the refit day was a median 8.5% off current_vol across the first 256 live rows.
// Real values from VOL.GOOG:US-HL.APMEM (refit 2026-11-06, pulled 2026-11-12); the earlier history is filler.
test('volatility now, its percentile and as_of come from the newest daily value, not the refit day', async () => {
  const hist = Array.from({ length: 70 }, (_, i) => new Date(Date.parse('2026-08-01T00:00:00Z') + i * 86_400_000).toISOString().slice(0, 10));
  const series = { result_date: '2026-11-06', data: { date: [...hist, '2026-11-06', '2026-11-09', '2026-11-10', '2026-11-11'], volatility: [...hist.map(() => 0.40), 0.4372, 0.4199, 0.3921, 0.3562], type: [...hist.map(() => 'historical'), 'historical', 'forecast', 'forecast', 'forecast'] },
    forecast: { current_vol: 0.3562, forecast: { horizon: [1, 5, 22], vol: [0.3562, 0.34, 0.31] } } };
  const home = mkdtempSync(join(tmpdir(), 'vlab-newest-')), v = fakeVlab({ series }), clock = { t: Date.parse('2026-11-12T13:00:00Z') }, evidence = createEvidenceStore({ home });
  try {
    const mcp = createVlabMcp({ auth: await signedIn(home, v, clock), fetchImpl: v.fetchImpl });
    const vol = createVolatility({ mcp, evidence, home, now: () => clock.t });
    const r = await vol.tool.handler({ ticker: 'GOOG:US' });
    assert.equal(r.volatility_pct, 35.62, 'the newest daily value, which is current_vol, not the refit day\'s 43.72');
    assert.equal(r.volatility_pct, r.forecast_pct.day, 'volatility now and the one-day forecast are the same number');
    assert.equal(r.percentile_1y, 1, 'the lowest point of its year, not the highest');
    assert.equal(r.as_of, '2026-11-11', 'dated by its newest value');
    assert.equal(r.params_as_of, '2026-11-06', 'the refit date stays on the row');
    vol.close();
  } finally { evidence.close(); rmSync(home, { recursive: true, force: true }); }
});

test('compact volatility context preserves failed forecast checks, dates and units', async () => {
  const home = mkdtempSync(join(tmpdir(), 'vlab-context-')), v = fakeVlab(), clock = { t: Date.parse('2026-11-12T13:00:00Z') }, evidence = createEvidenceStore({ home });
  let vol;
  try {
    const mcp = createVlabMcp({ auth: await signedIn(home, v, clock), fetchImpl: v.fetchImpl });
    vol = createVolatility({ mcp, evidence, home, now: () => clock.t });
    const row = await vol.tool.handler({ symbol: 'AAPL' }), context = await vol.context('AAPL');
    assert.equal(row.reproduction.status, 'mismatch', 'the fixture deliberately does not reproduce');
    assert.equal(context.verified, false, 'a failed forecast check must remain visible to a factor study');
    assert.deepEqual(context.reproduction, row.reproduction);
    assert.equal(context.params_as_of, row.params_as_of);
    assert.equal(context.fetched_day, '2026-11-12');
    assert.equal(context.unit, row.unit);
    assert.match(context.units.volatility_pct, /annualized percent/i);
    assert.match(context.units.expected_move_month_pct, /22 trading days/i);
    assert.match(context.assumption, /252 trading days/i);
  } finally { vol?.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); }
});

test('an unsigned-in desk returns an explicit unavailable volatility result with a recovery action', async () => {
  const home = mkdtempSync(join(tmpdir(), 'vlab-unavailable-')), v = fakeVlab(), evidence = createEvidenceStore({ home });
  let vol;
  try {
    const auth = createVlabAuth({ home, redirectUri: REDIRECT, fetchImpl: v.fetchImpl });
    vol = createVolatility({ mcp: createVlabMcp({ auth, fetchImpl: v.fetchImpl }), evidence, home });
    const result = await vol.tool.handler({ symbol: 'AAPL' });
    assert.equal(result.status, 'unavailable');
    assert.equal(result.as_of, null, 'no current observation was established');
    assert.equal(result.volatility_pct, null, 'absence cannot become an estimated volatility');
    assert.equal(result.expected_move_pct, null);
    assert.match(result.reason, /not signed in/i);
    assert.match(result.next_step, /sign in/i);
    const context = await vol.context('AAPL');
    assert.equal(context.status, 'unavailable', 'factor studies retain the failed dependency and recovery action');
    assert.equal(v.log.length, 0, 'no provider request is attempted without credentials');
  } finally { vol?.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); }
});

test('a published 21-day month stays 21 days in the expected move and compact context', async () => {
  const home = mkdtempSync(join(tmpdir(), 'vlab-month21-')), v = fakeVlab({ series: { forecast: { current_vol: 0.22, forecast: { horizon: [1, 5, 21], vol: [0.22, 0.23, 0.24] } } } }), clock = { t: Date.parse('2026-11-12T13:00:00Z') }, evidence = createEvidenceStore({ home });
  let vol;
  try {
    vol = createVolatility({ mcp: createVlabMcp({ auth: await signedIn(home, v, clock), fetchImpl: v.fetchImpl }), evidence, home, now: () => clock.t });
    const result = await vol.tool.handler({ symbol: 'AAPL' });
    assert.equal(result.forecast_pct.month, 24);
    assert.equal(result.expected_move_pct.month, 6.93, 'use the published 21-day forecast and its own horizon');
    assert.equal(result.forecast.month_horizon_days, 21);
    assert.equal(result.expected_move_horizons.month, 21);
    assert.ok(!result.forecast.horizon_days.includes(22), 'no unprovided 22-day forecast is manufactured');
    const context = await vol.context('AAPL');
    assert.equal(context.expected_move_month_days, 21);
    assert.equal(context.expected_move_month_pct, 6.93);
    assert.match(context.units.expected_move_month_pct, /21 trading days/);
  } finally { vol?.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); }
});

test('legacy cached monthly summaries normalize from the published curve without rewriting evidence', async () => {
  const { DatabaseSync } = await import('node:sqlite');
  const home = mkdtempSync(join(tmpdir(), 'vlab-month-cache-')), v = fakeVlab({ series: { forecast: { current_vol: 0.22, forecast: { horizon: [1, 5, 21], vol: [0.22, 0.23, 0.24] } } } }), clock = { t: Date.parse('2026-11-12T13:00:00Z') }, evidence = createEvidenceStore({ home });
  let vol;
  try {
    vol = createVolatility({ mcp: createVlabMcp({ auth: await signedIn(home, v, clock), fetchImpl: v.fetchImpl }), evidence, home, now: () => clock.t });
    const legacy = structuredClone(await vol.tool.handler({ symbol: 'AAPL' }));
    delete legacy.evidence_id; delete legacy.cached; delete legacy.expected_move_horizons; delete legacy.forecast.month_horizon_days;
    legacy.forecast_pct.month = null; legacy.expected_move_pct.month = null;
    const oldId = evidence.put({ tool: 'get_volatility', args: { ticker: 'AAPL:US', model: 'APMEM', day: '2026-11-12' }, payload: legacy });
    const index = new DatabaseSync(join(home, 'vlab.sqlite'));
    try { index.prepare('UPDATE vlab_rows SET evidence_id=?').run(oldId); } finally { index.close(); }
    const oldBytes = JSON.stringify(evidence.get(oldId).payload), calls = v.log.length;
    const restored = await vol.tool.handler({ symbol: 'AAPL' });
    assert.equal(restored.cached, true);
    assert.equal(restored.expected_move_pct.month, 6.93);
    assert.equal(restored.expected_move_horizons.month, 21);
    assert.equal(v.log.length, calls, 'normalizing retained inputs must not refetch the provider');
    assert.equal(JSON.stringify(evidence.get(oldId).payload), oldBytes, 'immutable legacy evidence remains byte-for-byte unchanged');
  } finally { vol?.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); }
});
