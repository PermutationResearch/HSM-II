// Strategy ideas: named textbook rules a backtest can start from. The launcher finds one by the words people use,
// selecting it hands series_backtest a rule it accepts as given, every idea trades on a series long enough for its
// windows, and no entry carries a result. Everything runs on rows built here; nothing touches the network.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { IDEAS } from '../series/ideas.mjs';
import { createSeriesDesk } from '../series/series-desk.mjs';
import { createSeriesResearch } from '../series/series-research.mjs';
import { createLauncher } from '../core/launcher.mjs';
import { stamp } from '../series/point-in-time.mjs';

const DAY = 86400, START = Date.UTC(2022, 0, 3) / 1000, BAR = { rule: 'period_end', lag_seconds: 0 };
// Slow up and down swings with deterministic day-to-day noise: long and short trends, highs, dips and stretches.
function swings(n = 900) {
  const closes = [100];
  for (let i = 1; i < n; i += 1) closes.push(closes[i - 1] * (1 + 0.004 * Math.cos(i / 60) + 0.015 * (((i * 7919 + 13) % 101) / 101 - 0.5)));
  return stamp(closes.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation: 'bar' });
}

function launcherFromDesk(t) {
  const home = mkdtempSync(join(tmpdir(), 'ideas-')), desk = createSeriesDesk({ home, readers: {}, now: () => (START + 1000 * DAY) * 1000 });
  t.after(() => { desk.close(); rmSync(home, { recursive: true, force: true }); });
  return createLauncher({ tools: () => [], collections: desk.catalogSearch });
}

test('the launcher finds an idea by the words people use, beside the named series', t => {
  const launcher = launcherFromDesk(t), first = query => launcher.search({ query }).results[0];
  assert.deepEqual([first('donchian breakout').type, first('donchian breakout').id], ['strategy_idea', 'range_breakout_20']);
  assert.equal(first('golden cross').id, 'ma_cross_50_200');
  assert.equal(first('connors rsi').id, 'rsi2_oversold');
  assert.equal(first('bollinger fade short').id, 'upper_band_fade');
  assert.equal(launcher.search({ query: 'strategy idea', limit: 40 }).total, IDEAS.length, 'every idea is listed');
  assert.ok(launcher.search({ query: 'BTC_CLOSE' }).results.some(r => r.type === 'series'), 'the catalog series are still there');
  const hit = first('pullback uptrend');
  assert.match(hit.detail, /^mean reversion idea, untested here: sma_diff\(price, 1 vs 200\) > 0 AND rsi\(price, 2\) <= 10\. /);
  assert.match(hit.detail, /the result is a candidate, not a strategy/);
  assert.deepEqual(hit.action, { tool: 'series_backtest', args: { rule: IDEAS.find(i => i.id === 'pullback_in_uptrend').rule, side: 'long' } });
});

test('selecting any idea gives series_backtest a rule it runs as given, and every idea trades', async t => {
  const home = mkdtempSync(join(tmpdir(), 'ideas-bt-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  const rows = swings(), data = { series_id: 'crypto:fixture:BTC-USD:1d', source: 'fixture', units: 'USD', as_of: 1, rows: rows.length, content_hash: '0'.repeat(64), publication: BAR, revision: { behavior: 'final' }, point_in_time: { status: 'yes', note: '' } };
  const load = async () => ({ series_id: data.series_id, kind: 'crypto', symbol: 'BTC-USD', interval: '1d', source: 'fixture', stored: false, rows, data });
  const research = createSeriesResearch({ load, db, now: () => (START + 1000 * DAY) * 1000 }), backtest = research.tools().find(x => x.name === 'series_backtest').handler;
  const launcher = launcherFromDesk(t), ids = new Set();
  let judged = 0;
  for (const hit of launcher.search({ query: 'strategy idea', limit: 40 }).results) {
    const r = await backtest({ asset: 'BTC', ...hit.action.args });
    assert.deepEqual([r.kind, r.label, r.side], ['series_backtest', 'candidate', hit.action.args.side], `${hit.id} runs as a candidate backtest on its own side`);
    assert.ok(r.trades >= 1, `${hit.id} trades at least once on 900 bars of swings (${r.trades})`);
    // The register counts every rule judged on a traded series once, across calls: each idea adds one trial.
    assert.equal(r.trials, ++judged, `${hit.id} adds one trial to the running count`);
    ids.add(r.id);
  }
  assert.equal(ids.size, IDEAS.length, 'each idea is a different candidate');
});

test('an idea is a name, a family, words, a rule, a side and a note: no figures from a test', () => {
  assert.equal(new Set(IDEAS.map(i => i.id)).size, IDEAS.length, 'ids are unique');
  for (const i of IDEAS) {
    assert.deepEqual(Object.keys(i), ['id', 'family', 'name', 'words', 'rule', 'side', 'note'], i.id);
    assert.ok(['trend', 'breakout', 'momentum', 'mean_reversion'].includes(i.family) && ['long', 'short'].includes(i.side), i.id);
    assert.ok(i.rule.every(c => c.series === null), `${i.id} reads only the traded series, so it runs on any series`);
    assert.doesNotMatch(`${i.name} ${i.note} ${i.words}`, /%|sharpe|return|profit|cagr|win rate|drawdown/i, `${i.id} claims no result`);
  }
});
