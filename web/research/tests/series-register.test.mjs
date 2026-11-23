// The register: a spec is hashed and stored before any of its data is read, every rule judged on a series is counted
// once and deflates the Sharpe, a window the desk read before a freeze is CONTAMINATED, and a frozen spec is graded
// only when the bars it was frozen on can be read back unchanged. Everything runs on rows built here.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { FINDER_VERSION, checkConditions, checkCosts, transform } from '../series/finder.mjs';
import { stamp } from '../series/point-in-time.mjs';
import { FILL, checkPins, createRegister, createViews, pinOf, specHash } from '../series/register.mjs';
import { createSeriesDesk } from '../series/series-desk.mjs';
import { createSeriesResearch } from '../series/series-research.mjs';
import { createJobRunner } from '../core/job-runner.mjs';

const DAY = 86400, START = Date.UTC(2023, 0, 2) / 1000, BAR = { rule: 'period_end', lag_seconds: 0 };
const noise = i => ((i * 7919 + 13) % 101) / 101 - 0.5;
const bars = closes => stamp(closes.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation: 'bar' });
const BTC = 'crypto:fixture:BTC-USD:1d', SIG = 'rate:fixture:SIG:1d';
// A traded series that rises two bars after the signal's 20-bar z-score was above 1, and otherwise drifts on noise.
function planted(n = 900) {
  const signal = Array.from({ length: n }, (_, i) => 50 + 8 * Math.sin(i / 9) + 6 * noise(i * 3)), z = transform(signal, 'zscore', { window: 20, level: true }), closes = [100];
  for (let j = 0; j < n - 1; j += 1) closes.push(closes[j] * (1 + (j >= 1 && z[j - 1] > 1 ? 0.012 : 0.004 * noise(j * 5) - 0.001)));
  return { signal, closes };
}
const RULE = [{ series: 'SIG', transform: 'zscore', window: 20, op: '>', value: 1 }], STATEMENT = 'BTC rises after the signal z-score is above one';

/** A research desk over the planted rows. `seen` bars are public; `change` edits what a later read returns. */
function fixture(t, { record = false } = {}) {
  const home = mkdtempSync(join(tmpdir(), 'register-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  const { signal, closes } = planted(), state = { seen: 700, clock: (START + 700 * DAY) * 1000, change: rows => rows, fail: false, loads: [] };
  const data = id => ({ series_id: id, source: 'fixture', units: 'USD', as_of: 1, rows: state.seen, content_hash: 'c'.repeat(64), publication: BAR, revision: { behavior: 'final' }, point_in_time: { status: 'yes', note: '' } });
  const views = createViews({ db, now: () => state.clock });
  const load = async a => {
    state.loads.push({ ...a, registered: db.prepare("SELECT COUNT(*) n FROM sqlite_master WHERE name='preregistrations'").get().n ? db.prepare('SELECT COUNT(*) n FROM preregistrations').get().n : 0 });
    if (state.fail) throw new Error('the source is down');
    const signalSeries = a.asset === 'SIG', id = signalSeries ? SIG : a.asset === 'ETH' ? 'crypto:fixture:ETH-USD:1d' : BTC;
    const rows = state.change(signalSeries ? stamp(signal.slice(0, state.seen).map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation: 'point' }) : bars(closes.slice(0, state.seen)), id);
    if (record) views.record(id, rows);   // what the series desk does on every read
    return { series_id: id, kind: signalSeries ? 'rate' : 'crypto', symbol: id.split(':')[2], interval: '1d', source: 'fixture', rows, data: data(id) };
  };
  const research = createSeriesResearch({ load, db, now: () => state.clock }), tool = name => research.tools().find(x => x.name === name).handler;
  return { db, state, tool, views };
}

test('a spec is hashed and stored before any of its data is read, and its id is that hash', async t => {
  const { db, state, tool } = fixture(t);
  const frozen = await tool('freeze_hypothesis')({ statement: STATEMENT, asset: 'BTC', rule: RULE });
  assert.ok(state.loads.length >= 2 && state.loads.every(l => l.registered === 1), 'the registration was already stored at every read of data');
  const written = { type: 'candidate', statement: STATEMENT, code_version: FINDER_VERSION, fill: FILL, series: { asset: 'BTC' }, rule: checkConditions(RULE), costs: checkCosts({}), split: {} };
  assert.match(frozen.id, /^[0-9a-f]{64}$/);
  assert.deepEqual([frozen.id, frozen.spec_sha256, frozen.fill], [specHash(written), specHash(written), 'next_close'], 'the id is the SHA-256 of the spec as written');
  const row = db.prepare('SELECT * FROM preregistrations').get();
  assert.equal(createHash('sha256').update(row.spec).digest('hex'), row.spec_sha256, 'the stored text hashes to its own key');
  assert.equal(specHash({ b: 1, a: [2, { d: 3, c: 4 }] }), specHash({ a: [2, { c: 4, d: 3 }], b: 1 }), 'field order does not change a hash');
  assert.match(frozen.note, /hashed and stored before its data was read; the hash names the spec, it is not a signature/);
  assert.equal(frozen.adopted, false);
  assert.equal(db.prepare('SELECT COUNT(*) n FROM hypotheses WHERE adopted_at IS NOT NULL').get().n, 0, 'registering adopts nothing');

  // The same statement and spec again: what was frozen, with no second run.
  const reads = state.loads.length, repeat = await tool('freeze_hypothesis')({ statement: STATEMENT, asset: 'BTC', rule: RULE });
  assert.deepEqual([repeat.id, repeat.already_frozen, state.loads.length, repeat.in_sample], [frozen.id, true, reads, frozen.in_sample]);
  assert.equal(db.prepare('SELECT COUNT(*) n FROM hypotheses').get().n, 1);
  // Any change to the spec is another spec.
  const other = await tool('freeze_hypothesis')({ statement: STATEMENT, asset: 'BTC', rule: [{ ...RULE[0], value: 1.1 }] });
  assert.notEqual(other.id, frozen.id);
  const costly = await tool('freeze_hypothesis')({ statement: STATEMENT, asset: 'BTC', rule: RULE, fee_bps: 20 });
  assert.ok(![frozen.id, other.id].includes(costly.id), 'costs are part of the spec');

  // A source that fails after registration leaves the registration, with its first time, and no frozen numbers.
  state.fail = true;
  const late = { statement: 'A rule written down while its source was down', asset: 'BTC', rule: RULE };
  await assert.rejects(tool('freeze_hypothesis')(late), /the source is down/);
  assert.deepEqual([db.prepare('SELECT COUNT(*) n FROM preregistrations').get().n, db.prepare('SELECT COUNT(*) n FROM hypotheses').get().n], [4, 3]);
  const firstTime = state.clock;
  state.fail = false; state.clock += 5 * DAY * 1000; state.seen = 705;
  const then = await tool('freeze_hypothesis')(late);
  assert.deepEqual([then.registered_at, then.frozen_at], [firstTime / 1000, state.clock / 1000], 'the registration keeps the time it was first written');

  // The older hit-rate form is registered the same way.
  const before = state.loads.length, plain = await tool('freeze_hypothesis')({ statement: 'An older hit-rate hypothesis', asset: 'BTC', rule: [{ feature: 'rsi_14', op: '<=', value: 30 }] });
  assert.match(plain.id, /^[0-9a-f]{64}$/);
  assert.equal(state.loads[before].registered, 5, 'its registration was stored before its read too');
  // A registration cannot be changed or removed.
  assert.throws(() => db.prepare('UPDATE preregistrations SET registered_at=0').run(), /append-only/);
  assert.throws(() => db.prepare('DELETE FROM preregistrations').run(), /append-only/);
});

test('every rule judged on a series is counted once, and the count deflates the Sharpe', async t => {
  const { db, tool } = fixture(t);
  // A weak rule on the traded series alone, so its deflated Sharpe has room to fall.
  const weak = [{ transform: 'percentile', window: 30, op: '<=', value: 30 }];
  const first = await tool('series_backtest')({ asset: 'BTC', rule: weak });
  assert.deepEqual([first.trials, first.cumulative_trials], [1, 1]);
  assert.match(first.note, /Deflated for one rule/);
  assert.equal(JSON.stringify(await tool('series_backtest')({ asset: 'BTC', rule: weak })), JSON.stringify(first), 'the same rule again is the same trial, and the same bytes');

  const found = await tool('series_rule_search')({ asset: 'BTC', signals: ['SIG'], transforms: ['zscore', 'percentile'], window: 20 });
  assert.ok(found.trials > 10);
  assert.equal(found.cumulative_trials, found.trials + 1, 'the search counts the backtest before it');
  assert.match(found.note, new RegExp(`counts the ${found.trials + 1} rules judged on this series so far`));
  assert.equal(JSON.stringify(await tool('series_rule_search')({ asset: 'BTC', signals: ['SIG'], transforms: ['zscore', 'percentile'], window: 20 })), JSON.stringify(found), 'the same search again adds nothing');

  const second = await tool('series_backtest')({ asset: 'BTC', rule: weak });
  assert.deepEqual([second.trials, second.cumulative_trials], [found.trials + 1, found.trials + 1], 'the same rule is now deflated for everything tried since');
  assert.ok(second.deflated_sharpe < first.deflated_sharpe, `more trials on the series lower the deflated Sharpe (${first.deflated_sharpe} then ${second.deflated_sharpe})`);
  assert.deepEqual([second.sharpe, second.id], [first.sharpe, first.id], 'the rule and its raw numbers did not change');
  assert.ok((await tool('series_backtest')({ asset: 'BTC', rule: weak, trials: 5 })).trials === found.trials + 1, 'a smaller count passed in does not lower it');
  assert.equal((await tool('series_backtest')({ asset: 'BTC', rule: weak, trials: 5000 })).trials, 5000, 'a larger one is used');

  // A search is deflated the same way: the same search on a desk that had already judged 1,000 rules on the series.
  const alone = { asset: 'BTC', transforms: ['percentile'], window: 30 }, clean = fixture(t), used = fixture(t);
  createRegister({ db: used.db }).countTrials({ series_id: BTC, tool: 'earlier searches', trials: 1000, what: {} });
  const fresh = await clean.tool('series_rule_search')(alone), late = await used.tool('series_rule_search')(alone);
  assert.deepEqual([fresh.cumulative_trials, late.cumulative_trials, late.trials], [fresh.trials, fresh.trials + 1000, fresh.trials]);
  assert.deepEqual([late.top_id, late.top_holdout_sharpe], [fresh.top_id, fresh.top_holdout_sharpe], 'the same candidate with the same raw numbers');
  assert.ok(fresh.top_deflated_sharpe > 0.3 && late.top_deflated_sharpe < fresh.top_deflated_sharpe / 2, `the earlier trials deflate it (${fresh.top_deflated_sharpe} against ${late.top_deflated_sharpe})`);

  // The older forms count too: a scored rule, a hold-N backtest, a hit-rate search.
  const total = () => db.prepare('SELECT SUM(trials) n FROM trial_ledger WHERE series_id=?').get(BTC).n, base = total();
  await tool('series_score_rule')({ asset: 'BTC', rule: [{ feature: 'rsi_14', op: '<=', value: 40 }] });
  await tool('series_backtest')({ asset: 'BTC', rule: [{ feature: 'rsi_14', op: '<=', value: 40 }] });
  assert.equal(total(), base + 2);
  const lift = await tool('series_rule_search')({ asset: 'BTC', objective: 'lift' });
  assert.equal(total(), base + 2 + lift.trials);
  // Another traded series has its own count.
  assert.equal((await tool('series_backtest')({ asset: 'ETH', rule: weak })).cumulative_trials, 1);
  // A count never goes down and is never removed.
  assert.throws(() => db.prepare('UPDATE trial_ledger SET trials = trials - 1').run(), /never goes down/);
  assert.throws(() => db.prepare('DELETE FROM trial_ledger').run(), /append-only/);
  const register = createRegister({ db });
  assert.throws(() => register.countTrials({ series_id: BTC, tool: 'x', trials: 0, what: {} }), /at least 1/);
  assert.equal(register.countTrials({ series_id: 'a', tool: 'x', trials: 7, what: { k: 1 } }), 7);
  assert.equal(register.countTrials({ series_id: 'a', tool: 'x', trials: 9, what: { k: 1 } }), 9, 'the same rules counted higher later keep the higher count');
  assert.equal(register.countTrials({ series_id: 'a', tool: 'x', trials: 3, what: { k: 1 } }), 9);
});

test('a window the desk read before the freeze is CONTAMINATED; the freeze\'s own read does not mark it', async t => {
  const { db, state, tool, views } = fixture(t, { record: true });
  const fresh = await tool('freeze_hypothesis')({ statement: STATEMENT, asset: 'BTC', rule: RULE });
  assert.deepEqual(fresh.windows_viewed, { train: 'no recorded view', validation: 'no recorded view', holdout: 'no recorded view' }, 'nothing had been read before this spec was registered');
  assert.equal(db.prepare('SELECT COUNT(*) n FROM viewed_windows').get().n, 2, 'its own reads are on the record now');
  const next = await tool('freeze_hypothesis')({ statement: 'The same rule, written down after the first run', asset: 'BTC', rule: RULE });
  assert.deepEqual(next.windows_viewed, { train: 'CONTAMINATED', validation: 'CONTAMINATED', holdout: 'CONTAMINATED' });
  assert.match(next.note, /A window marked CONTAMINATED had been read on this desk before the freeze/);
  assert.deepEqual(JSON.parse(db.prepare('SELECT spec FROM hypotheses WHERE id=?').get(next.id).spec).windows_viewed, next.windows_viewed, 'the labels are frozen with the spec');
  assert.deepEqual((await tool('freeze_hypothesis')({ statement: STATEMENT, asset: 'BTC', rule: RULE })).windows_viewed, fresh.windows_viewed, 'a spec frozen clean stays as it was frozen');

  // Only the part that was read is marked: an early stretch of another series, then a rule frozen on all of it.
  const { closes } = planted(), eth = 'crypto:fixture:ETH-USD:1d';
  views.record(eth, bars(closes.slice(0, 200)));
  const partly = await tool('freeze_hypothesis')({ statement: 'ETH after only its first 200 bars were read', asset: 'ETH', rule: [{ transform: 'rsi', window: 14, op: '>', value: 55 }] });
  assert.deepEqual(partly.windows_viewed, { train: 'CONTAMINATED', validation: 'no recorded view', holdout: 'no recorded view' });
  // A view of a signal series marks the windows of a rule that reads it.
  assert.equal(views.before(SIG, START, START + DAY, views.mark()), true);
  assert.equal(views.before('rate:fixture:OTHER:1d', START, START + DAY, views.mark()), false);
  assert.throws(() => db.prepare('DELETE FROM viewed_windows').run(), /append-only/);
  assert.throws(() => db.prepare('UPDATE viewed_windows SET at=0').run(), /append-only/);
  assert.ok(state.loads.length > 0);
});

test('the series desk records every read: a chart, a study read and an export', async t => {
  const home = mkdtempSync(join(tmpdir(), 'register-desk-')), NOW = Date.UTC(2026, 10, 8, 12);
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const coinbase = async ({ days }) => { const end = Math.floor(NOW / 1000 / DAY) * DAY; return { symbol: 'BTC-USD', source: 'Coinbase', note: 'n', rows: Array.from({ length: Math.min(days, 400) }, (_, i) => ({ time: end - i * DAY, open: 1, high: 2, low: 1, close: 1.5 + (i % 7) / 10, volume: 1 })).reverse() }; };
  const jobs = createJobRunner({ home, now: () => NOW }), desk = createSeriesDesk({ home, jobs, now: () => NOW, readers: { coinbase } });
  t.after(() => { desk.close(); jobs.close(); });
  const id = 'crypto:coinbase:BTC-USD:1d', seen = () => desk.db.prepare('SELECT series_id, from_time, to_time FROM viewed_windows ORDER BY id').all();
  assert.deepEqual(seen(), []);
  const chart = await desk.getSeries({ asset: 'BTC', days: 100 });
  assert.deepEqual(seen().map(v => ({ ...v })), [{ series_id: id, from_time: chart.rows[0].time, to_time: chart.rows.at(-1).time }]);
  const study = await desk.load({ asset: 'BTC', days: 300 });
  assert.deepEqual({ ...seen()[1] }, { series_id: id, from_time: study.rows[0].time, to_time: study.rows.at(-1).time });
  await desk.load({ asset: 'BTC', days: 300 });
  assert.equal(seen().length, 2, 'the same range again is the same view');
  assert.equal((await jobs.settled(desk.backfill({ asset: 'BTC', days: 50 }).job.id)).status, 'done');
  const stored = await desk.load({ series_id: id });
  assert.deepEqual({ ...seen()[2] }, { series_id: id, from_time: stored.rows[0].time, to_time: stored.rows.at(-1).time }, 'a read of the stored copy');
  const from = stored.rows[5].time, to = stored.rows[20].time, exported = desk.exportData({ series_id: id, format: 'json', from, to });
  assert.equal(exported.rows, 16);
  assert.deepEqual(seen().slice(3).map(v => ({ ...v })), [{ series_id: id, from_time: from, to_time: to }], 'an export of part of it');
});

test('a frozen spec is graded only when the bars it was frozen on read back unchanged', async t => {
  const { db, state, tool } = fixture(t);
  const frozen = await tool('freeze_hypothesis')({ statement: STATEMENT, asset: 'BTC', rule: RULE });
  const pins = JSON.parse(db.prepare('SELECT spec FROM hypotheses WHERE id=?').get(frozen.id).spec).pins;
  assert.deepEqual(pins.map(p => [p.series_id, p.rows, p.from, p.to]), [[BTC, 700, START, START + 699 * DAY], [SIG, 700, START, START + 699 * DAY]]);
  assert.ok(pins.every(p => /^[0-9a-f]{64}$/.test(p.content_hash) && p.content_hash !== 'c'.repeat(64)), 'a pin hashes the rows themselves');

  state.seen = 900; state.clock = (START + 900 * DAY) * 1000;
  const graded = await tool('grade_hypothesis')({ id: frozen.id });
  assert.deepEqual([graded.status, graded.data_check, graded.out_of_sample.bars], ['graded', 'verified', 200], 'more bars after the freeze change nothing about the pinned ones');
  assert.ok(state.loads.at(-1).days >= 902, `the read reaches back to the first pinned bar (${state.loads.at(-1).days} days)`);

  // One old close restated by the source.
  state.change = (rows, id) => (id === BTC ? rows.map((r, i) => (i === 100 ? { ...r, close: r.close * 1.0001 } : r)) : rows);
  await assert.rejects(tool('grade_hypothesis')({ id: frozen.id }), /crypto:fixture:BTC-USD:1d: the bars from 2023-01-02 to 2024-12-01 differ from the bars this spec was frozen on/);
  // The history of a series its rule reads.
  state.change = (rows, id) => (id === SIG ? rows.map((r, i) => (i === 5 ? { ...r, close: r.close + 1 } : r)) : rows);
  await assert.rejects(tool('grade_hypothesis')({ id: frozen.id }), /rate:fixture:SIG:1d: the bars .* differ/);
  // Early bars no longer returned.
  state.change = (rows, id) => (id === BTC ? rows.slice(10) : rows);
  await assert.rejects(tool('grade_hypothesis')({ id: frozen.id }), /690 of the 700 bars this spec was frozen on .* can be read back\. Not graded/);
  assert.equal(JSON.parse(db.prepare('SELECT last_grade FROM hypotheses WHERE id=?').get(frozen.id).last_grade).status, 'graded', 'a refused grade records nothing');
  state.change = rows => rows;
  assert.equal((await tool('grade_hypothesis')({ id: frozen.id })).data_check, 'verified');

  // A spec frozen before pins were kept cannot be checked, and says so.
  const old = db.prepare('SELECT * FROM hypotheses WHERE id=?').get(frozen.id), { pins: _pins, ...legacy } = JSON.parse(old.spec);
  // The database takes a hypothesis only from a spec preregistered at or before its freeze (order-rules.mjs); a home
  // from before the register keeps its old rows, which this stands in for.
  db.prepare('INSERT INTO preregistrations (spec_sha256, spec, registered_at) VALUES (?, ?, ?)').run('11111111-2222-4333-8444-555555555555', JSON.stringify(legacy), old.frozen_at);
  db.prepare('INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample) VALUES (?, ?, ?, ?, ?, ?)').run('11111111-2222-4333-8444-555555555555', old.statement, JSON.stringify(legacy), old.frozen_at, old.data_end, old.in_sample);
  const unverified = await tool('grade_hypothesis')({ id: '11111111-2222-4333-8444-555555555555' });
  assert.deepEqual([unverified.status, unverified.data_check], ['graded', 'unverified_legacy']);
  assert.match(unverified.note, /cannot be checked against today's \(unverified_legacy\)/);

  // The hit-rate form is pinned and checked the same way.
  state.seen = 700; state.clock = (START + 700 * DAY) * 1000;
  const plain = await tool('freeze_hypothesis')({ statement: 'An older hit-rate hypothesis', asset: 'BTC', rule: [{ feature: 'rsi_14', op: '<=', value: 30 }] });
  state.seen = 900; state.clock = (START + 900 * DAY) * 1000;
  assert.equal((await tool('grade_hypothesis')({ id: plain.id })).data_check, 'verified');
  state.change = rows => rows.map((r, i) => (i === 3 ? { ...r, close: r.close + 1 } : r));
  await assert.rejects(tool('grade_hypothesis')({ id: plain.id }), /differ from the bars this spec was frozen on/);

  // The check itself.
  const series = { series_id: 'x', rows: bars([1, 2, 3, 4]) }, pin = pinOf(series);
  assert.doesNotThrow(() => checkPins([pin], [{ series_id: 'x', rows: bars([1, 2, 3, 4, 5]) }]));
  assert.throws(() => checkPins([pin], []), /was not read again/);
});
