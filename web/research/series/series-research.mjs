// Series research tools (2026-11-08): base rates, rule scoring, a rule search, backtests, regimes and correlation over
// any series the series desk can load, and hypotheses frozen with their rule and graded later only on data that
// arrived after the freeze. Hypotheses live in the series database in the workspace home.
import { FEATURES, MIN_ROWS, backtest, checkRule, correlation, describeRule, features, fires, forward, labelStats, regimes, ruleSearch, scoreRule } from './series-compute.mjs';

import { round, schema } from '../core/lifecycle.mjs';
import { CHANGES, CHECKS, FINDER_VERSION, OBJECTIVES, TRANSFORMS, buyAndHold, candidateId, checkConditions, checkCosts, createFrame, curve, describeConditions, guard, judge, kpis, returns, search, windows } from './finder.mjs';
import { seedOf } from './guardrails.mjs';
import { orderRules, recordGrade } from './order-rules.mjs';
import { FILL, VIEW_LABELS, checkPins, createRegister, daysFor, pinOf } from './register.mjs';
import { SERIES_KINDS } from './series-desk.mjs';

export function createSeriesResearch({ load, db, now = () => Date.now() }) {
  db.exec(`CREATE TABLE IF NOT EXISTS hypotheses (id TEXT PRIMARY KEY, statement TEXT NOT NULL, spec TEXT NOT NULL, frozen_at INTEGER NOT NULL, data_end INTEGER NOT NULL, in_sample TEXT NOT NULL, last_grade TEXT, graded_at INTEGER)`);
  // adopted_at is written only by the owner's command (series/adopt-spec.mjs). Nothing in this module sets it.
  if (!db.prepare('PRAGMA table_info(hypotheses)').all().some(c => c.name === 'adopted_at')) db.exec('ALTER TABLE hypotheses ADD COLUMN adopted_at INTEGER');
  // The register (register.mjs): specs hashed before their data is read, every rule judged on a series, and the bars
  // a frozen spec was chosen on.
  const register = createRegister({ db, now });
  orderRules(db);   // the experiment order, enforced by the database (order-rules.mjs)
  async function rowsFor(args, min = MIN_ROWS) {
    const s = await load(args);
    if (s.rows.length < min) throw new Error(`${s.series_id} has ${s.rows.length} rows; studies need at least ${min} (thin data). Backfill more history or use a longer days.`);
    return s;
  }
  // `data` is the series desk's account of what was used: units, when it was read, how it is published and revised,
  // whether the study is point-in-time, and a hash of exactly these rows, so the same hash means the same result.
  const head = s => ({ series_id: s.series_id, symbol: s.symbol, interval: s.interval, source: s.source, stored: s.stored, rows: s.rows.length, from: s.rows[0]?.time, to: s.rows.at(-1)?.time, observed_at: Math.floor(now() / 1000), ...(s.data ? { data: s.data } : {}) });
  const overlap = h => (h > 1 ? `Outcomes over ${h} bars overlap from one bar to the next, so samples are not independent.` : '');

  async function seriesLabelStats(args = {}) { const s = await rowsFor(args); return { kind: 'series_label_stats', ...head(s), ...labelStats(s.rows, args), note: `Base rate of the forward move on every bar, split by time (first 70% train); training outcomes crossing into holdout are excluded. ${overlap(args.horizon ?? 5)}` }; }
  async function seriesScoreRule(args = {}) { const s = await rowsFor(args); register.countTrials({ series_id: s.series_id, tool: 'series_score_rule', trials: 1, what: args }); return { kind: 'series_rule_score', ...head(s), ...scoreRule(s.rows, args), note: `Hit rate when the rule fires against the base rate in the same period; lift = hit rate / base rate. Training outcomes crossing into holdout are excluded. ${overlap(args.horizon ?? 5)} Features use closes up to the bar; outcomes start after it.` }; }
  // The candidate finder (finder.mjs): rules over transforms of the traded series and of other catalog series, each
  // read as of the traded bar's end. Every result is a candidate, with its training and test numbers side by side.
  const isSeriesId = name => SERIES_KINDS.includes(name.split(':')[0]) && name.split(':').length >= 4;
  async function frameFor(args, names) {
    const traded = await rowsFor(args, 250), wanted = [...new Set(names.map(n => String(n).trim()).filter(Boolean))];
    if (wanted.length > 4) throw new Error('a search reads at most four other series');
    const others = await Promise.all(wanted.map(async name => ({ name, loaded: await load(isSeriesId(name) ? { series_id: name } : { asset: name, days: args.days ?? 1825 }) })));
    for (const o of others) if (o.loaded.rows.length < 60) throw new Error(`${o.name} has ${o.loaded.rows.length} rows; a condition needs at least 60`);
    const frame = createFrame({ name: null, rows: traded.rows, level: traded.kind === 'rate' }, others.map(o => ({ name: o.name, rows: o.loaded.rows, level: o.loaded.kind === 'rate' })));
    const about = d => (d ? { series_id: d.series_id, units: d.units, as_of: d.as_of, rows: d.rows, content_hash: d.content_hash, revision: d.revision.behavior, point_in_time: d.point_in_time.status } : null);
    // A candidate's id names the data its own conditions read: the traded series and the series those conditions name.
    const hashOf = new Map(others.map(o => [o.name, o.loaded.data?.content_hash])), hashes = conditions => [traded.data?.content_hash, ...new Set(conditions.map(c => c.series).filter(Boolean))].map((x, i) => (i ? hashOf.get(x) : x)).filter(Boolean);
    return { traded, frame, hashes, loaded: [traded, ...others.map(o => o.loaded)], signals: others.map(o => ({ name: o.name, ...about(o.loaded.data) })),
      not_point_in_time: [traded, ...others.map(o => o.loaded)].filter(x => ['no', 'unknown', 'from_capture'].includes(x.data?.point_in_time.status)).map(x => x.series_id) };
  }
  const caution = set => (set.not_point_in_time.length ? ` Not point-in-time: ${set.not_point_in_time.join(', ')} (the provider revises past values or does not say; a stored series keeps first-published values only from the day it was first stored), so history here may differ from what was known then.` : '');
  const TIMING = 'A condition is judged at the end of each bar from values public by then; the position is held while the rule is true and taken one bar after the signal; fee and slippage are charged on every change of position.';
  const GUARDS = { checks: CHECKS, deflated_sharpe: 'over the bars the search saw (training and validation), against the luckiest of all rules tried', sharpe_ci95: 'block bootstrap of the final window, 1000 resamples', random_entry_percentile: 'share of 500 random-entry strategies with the same holds and costs it equals or beats, on the final window',
    meaning: 'clears_checks is true only when all three hold. A candidate that clears them is still a candidate.' };
  const NOT_A_STRATEGY = 'A candidate becomes a strategy only through a frozen spec the owner adopts; no tool can adopt one.';
  const SHOWN = 'The reader sees this card in full. Cite only the figures your answer turns on; the whole result is in the evidence.';
  // The numbers an answer quotes, as plain top-level fields: a figure inside a nested object or a list cannot be cited
  // by field name, so the model would have to read it back through zoom_evidence or leave it out.
  const headline = (k, checks, held) => ({ train_sharpe: k.train?.sharpe ?? null, validation_sharpe: k.validation?.sharpe ?? null, holdout_sharpe: k.holdout?.sharpe ?? null, holdout_return_per_year_pct: k.holdout?.return_per_year_pct ?? null, holdout_max_drawdown_pct: k.holdout?.max_drawdown_pct ?? null, holdout_trades: k.holdout?.trades ?? null,
    buy_hold_holdout_sharpe: held?.sharpe ?? null, deflated_sharpe: checks.deflated_sharpe, sharpe_ci95_low: checks.sharpe_ci95?.[0] ?? null, sharpe_ci95_high: checks.sharpe_ci95?.[1] ?? null, random_entry_percentile: checks.random_entry_percentile, clears_checks: checks.clears_checks });
  async function candidateSearch(args) {
    const set = await frameFor(args, args.signals ?? []), costs = checkCosts(args), split = windows(set.frame.bars, args), s = set.traded;
    const found = search(set.frame, { series: [null, ...set.signals.map(x => x.name)], transforms: args.transforms ?? Object.keys(TRANSFORMS), window: args.window ?? 30, objective: args.objective ?? 'sharpe', top: args.top ?? 5, cleaning: args.cleaning ?? 'drop', costs, split });
    const idOf = conditions => candidateId({ conditions, traded: s.series_id, costs, hashes: set.hashes(conditions) }), held = name => buyAndHold(set.frame.bars, found.used[name], costs.side), finalHold = held('test');
    // A small curve for each shown candidate's card: 48 points over every bar, and the point where the out-of-sample window starts.
    const every = set.frame.bars.slice(1).map((_, i) => i), testFrom = set.frame.bars[found.used.test[0]].time;
    const spark = run => { const points = curve(set.frame.bars, run.r, every, costs.side, 48); return { from: points[0].time, to: points.at(-1).time, out_of_sample_from: points.findIndex(p => p.time >= testFrom), rule: points.map(p => round(p.equity, 3)), hold: points.map(p => round(p.buy_hold, 3)) }; };
    // The deflated Sharpe counts every rule judged on this series so far, not this search alone.
    const tried = register.countTrials({ series_id: s.series_id, tool: 'series_rule_search', trials: found.trials, what: { code_version: FINDER_VERSION, series: [null, ...set.signals.map(x => x.name)], transforms: args.transforms ?? Object.keys(TRANSFORMS), window: args.window ?? 30, objective: args.objective ?? 'sharpe', cleaning: args.cleaning ?? 'drop', costs, split: only(args, SPLIT_KEYS) } });
    const rules = found.candidates.map(c => { const id = idOf(c.conditions), checks = guard(c.run, found.used, { trials: tried, variance: found.trial_sharpe_variance, seed: seedOf(id) });
      return { id, family: { id: `fam_${id.slice(5, 13)}`, members: c.family.members, also: c.family.also.map(x => describeConditions(x, s.symbol)) }, text: describeConditions(c.conditions, s.symbol), rule: c.conditions, train: c.train, validation: c.validation, holdout: c.test, out_of_sample: 'holdout', ...checks, firing_today: c.firing_today, spark: spark(c.run) }; });
    const best = rules[0], top = best ? Object.fromEntries(Object.entries({ id: best.id, text: best.text, firing_today: best.firing_today, ...headline({ train: best.train, validation: best.validation, holdout: best.holdout }, best, finalHold) }).map(([k, v]) => [`top_${k}`, v])) : {};
    // No clock in a candidate result: the same stored data must give the same bytes whenever it is run.
    // The clock is left out and the long account of the data goes last, after the numbers an answer needs.
    const { observed_at: _clock, data: about, ...base } = head(s);
    // What the model is given of this result (the reader sees the cards): the numbers an answer cites, first, and no curves.
    // The chat shows the model at most 48 citable numbers a result, top-level ones first, so the headline figures lead.
    const model_card = { kind: 'series_rule_search', card_shown: 'candidate cards', note: SHOWN, label: 'candidates', trials: found.trials, cumulative_trials: tried, families: found.families, ...top, eligible: found.eligible, objective: args.objective ?? 'sharpe', buy_hold_holdout_sharpe: finalHold.sharpe,
      rules: rules.map(r => ({ id: r.id, text: r.text, firing_today: r.firing_today, near_duplicates: r.family.members - 1, ...headline({ train: r.train, validation: r.validation, holdout: r.holdout }, r) })),
      series_id: s.series_id, windows: split.described, costs, signals: set.signals.map(x => x.name), out_of_sample: 'holdout' };
    return { kind: 'series_rule_search', ...base, label: 'candidates', objective: args.objective ?? 'sharpe', code_version: FINDER_VERSION, trials: found.trials, cumulative_trials: tried, eligible: found.eligible, families: found.families, ...top, min_trades: found.min_trades,
      searched: { series: [s.series_id, ...set.signals.map(x => x.name)], transforms: args.transforms ?? Object.keys(TRANSFORMS), window: args.window ?? 30, singles: found.singles, pairs: found.pairs },
      windows: split.described, costs, cleaning: found.cleaning, dropped_bars: found.dropped_bars, buy_hold: { train: held('train'), validation: held('validation'), holdout: held('test') }, guardrails: GUARDS,
      rules, signals: set.signals, latest_bar: s.rows.at(-1).time, model_card, data: about,
      note: `Candidates, not strategies. ${found.trials} rules were tried; thresholds came from training, rules were ranked on validation, and only the holdout columns are out-of-sample. Near-duplicates are folded into ${found.families} families, each shown by its best member. The deflated Sharpe counts the ${tried} rules judged on this series so far. ${NOT_A_STRATEGY} ${TIMING}${caution(set)}` };
  }
  async function candidateRun(args) {
    const conditions = checkConditions(args.rule), set = await frameFor(args, conditions.map(c => c.series).filter(Boolean)), costs = checkCosts(args), split = windows(set.frame.bars, args), s = set.traded, bars = set.frame.bars;
    const j = judge(set.frame, conditions, costs, split), every = bars.slice(1).map((_, i) => i), whole = kpis(bars, j.r, j.pos, every), held = set_ => buyAndHold(bars, set_, costs.side), all = held(every), id = candidateId({ conditions, traded: s.series_id, costs, hashes: set.hashes(conditions) });
    // Deflated for the larger of what the caller says the search tried and every rule judged on this series so far.
    const cumulative = register.countTrials({ series_id: s.series_id, tool: 'series_backtest', trials: 1, what: { code_version: FINDER_VERSION, rule: conditions, costs, split: only(args, SPLIT_KEYS) } });
    const trials = Math.max(Number.isInteger(args.trials) && args.trials > 1 ? args.trials : 1, cumulative), checks = guard(j, split, { trials, seed: seedOf(id) }), k = { train: j.train, validation: j.validation, holdout: j.test };
    const { observed_at: _clock, data: about, ...base } = head(s);
    const text = describeConditions(conditions, s.symbol), lead = headline(k, checks, held(split.test));
    // The terms and the whole-period numbers, written once: the result and the model's card both carry them.
    const terms = { position: 'while_true', side: costs.side, fee_bps: costs.fee_bps, slippage_bps: costs.slippage_bps, funding_bps_per_day: costs.funding_bps_per_day, borrow_bps_per_year: costs.borrow_bps_per_year };
    const totals = { trades: whole.trades, win_rate: whole.hit_rate, total_return_pct: whole.total_return_pct, cagr_pct: whole.return_per_year_pct, max_drawdown_pct: whole.max_drawdown_pct, exposure: round(whole.pct_time_active / 100, 3),
      buy_hold_return_pct: all.total_return_pct, buy_hold_cagr_pct: all.return_per_year_pct, sharpe: whole.sharpe, buy_hold_sharpe: all.sharpe, average_hold_bars: whole.average_hold_bars };
    const model_card = { kind: 'series_backtest', card_shown: 'backtest chart and candidate card', note: SHOWN, label: 'candidate', text, ...totals, ...lead, trials, cumulative_trials: cumulative, firing_today: j.firing_today, ...terms, rule: conditions, id, series_id: s.series_id, windows: split.described, out_of_sample: 'holdout', signals: set.signals.map(x => x.name) };
    const result = { kind: 'series_backtest', ...base, label: 'candidate', id, code_version: FINDER_VERSION, rule: conditions, text, trials, cumulative_trials: cumulative, ...lead, sharpe_ci95: checks.sharpe_ci95, firing_today: j.firing_today, ...terms, ...totals,
      kpis: { all: whole, train: j.train, validation: j.validation, holdout: j.test }, out_of_sample: 'holdout', buy_hold: { all, train: held(split.train), validation: held(split.validation), holdout: held(split.test) }, windows: split.described,
      guardrails: GUARDS, latest_bar: s.rows.at(-1).time, signals: set.signals, model_card, data: about, curve: curve(bars, j.r, every, costs.side),
      note: `A candidate, not a strategy. ${trials > 1 ? `Deflated for ${trials} rules tried (${cumulative} judged on this series so far).` : 'Deflated for one rule: if this rule came out of a search, pass that search\'s trials so the deflated Sharpe counts them.'} ${NOT_A_STRATEGY} Paper only. ${TIMING} Funding and borrow are charged only as the rates given (${costs.funding_bps_per_day} bp a day, ${costs.borrow_bps_per_year} bp a year); no funding history is read. Out-of-sample is ${split.described.test_from} to ${split.described.test_to}.${caution(set)}` };
    return { result, set, split };
  }
  const candidateBacktest = async args => (await candidateRun(args)).result;
  async function seriesRuleSearch(args = {}) { if ((args.objective ?? 'sharpe') !== 'lift') return candidateSearch(args); const s = await rowsFor(args, 250); const r = ruleSearch(s.rows, args); register.countTrials({ series_id: s.series_id, tool: 'series_rule_search:lift', trials: Math.max(1, r.trials), what: args }); return { kind: 'series_rule_search', ...head(s), ...r, note: `${r.trials} rules tried and ranked on train lift; read the holdout columns, not train, and expect the best of many to look better than it is. ${overlap(args.horizon ?? 5)}` }; }
  async function seriesBacktest(args = {}) { if (Array.isArray(args.rule) && args.rule.some(c => c?.transform)) return candidateBacktest(args); const s = await rowsFor(args); register.countTrials({ series_id: s.series_id, tool: 'series_backtest:hold', trials: 1, what: args }); return { kind: 'series_backtest', ...head(s), ...backtest(s.rows, args), note: 'Paper only: enters at the close of the bar after the signal\'s value was public (the next bar for market data), holds a fixed number of bars, no overlapping positions, fees each side as given; no slippage, funding or borrow costs. Past bars, not a forecast. The full-history figures include the first 70% of the bars, which is where a lift rule search picks its rules: for a rule that came from a search, report `holdout` (the last 30%) and say how many rules the search tried.' }; }
  async function seriesRegimes(args = {}) { const s = await rowsFor(args); return { kind: 'series_regimes', ...head(s), ...regimes(s.rows, args), note: 'Regimes from the close against its 50-bar mean and 20-bar volatility against its median over the whole series (that median uses later data, so the labels are descriptive, not tradable).' }; }
  async function correlationStudy({ a, b, window = 30, days = 730 } = {}) {
    if (!a?.asset && !a?.series_id) throw new Error('a needs asset (and kind) or series_id');
    if (!b?.asset && !b?.series_id) throw new Error('b needs asset (and kind) or series_id');
    const [sa, sb] = await Promise.all([load({ days, ...a }), load({ days, ...b })]);
    const r = correlation(sa.rows, sb.rows, { window: Math.min(Math.max(window, 10), 250) });
    if (r.shared_points < 40) throw new Error(`only ${r.shared_points} shared days between ${sa.series_id} and ${sb.series_id}`);
    return { kind: 'correlation_study', a: head(sa), b: head(sb), observed_at: Math.floor(now() / 1000), ...r, note: 'Daily log returns use the last recorded observation from each input per UTC day, matched by day; the plotted time is the end of that day. A 24/7 series and a business-day series share only business days. This is an end-of-day comparison, not an intraday or executable alignment. Lag k pairs A with B k shared days earlier, so a high positive-lag value means B moved first. Correlation is not causation and shifts over time (see the rolling line).' };
  }

  // A frozen candidate spec: the rule, its costs and windows as they were, with the numbers seen at the freeze. It is
  // still a candidate. Only the owner's command can mark it adopted; grading uses bars after the freeze alone.
  const SERIES_KEYS = ['asset', 'kind', 'interval', 'source', 'series_id', 'days'], SPLIT_KEYS = ['holdout_pct', 'validation_pct', 'test_from', 'test_to', 'train_from', 'exclude'];
  const only = (from, keys) => Object.fromEntries(keys.filter(k => from[k] !== undefined).map(k => [k, from[k]]));
  // Freezing is pre-registration: the spec is checked, hashed and stored before any of its data is read, and its id
  // is that hash. Then the backtest runs once, the bars it read are pinned, and each window the desk had already read
  // is labelled. The same statement and spec again returns what was frozen, never a second run.
  const statementOf = statement => { const text = String(statement ?? '').trim(); if (text.length < 10 || text.length > 500) throw new Error('statement must say the hypothesis in 10–500 characters'); return text; };
  const REGISTERED = 'Its spec was hashed and stored before its data was read; the hash names the spec, it is not a signature.';
  const stored = id => db.prepare('SELECT * FROM hypotheses WHERE id=?').get(id);
  const again = h => { const spec = JSON.parse(h.spec), candidate = spec.type === 'candidate';
    return { kind: 'hypothesis', ...(candidate ? { spec: 'candidate' } : {}), id: h.id, statement: h.statement, series_id: spec.series_id ?? spec.pins?.[0]?.series_id ?? null, rule: candidate ? describeConditions(spec.rule, spec.series_id) : describeRule(spec.rule), ...(candidate ? { candidate_id: spec.candidate_id } : {}), spec_sha256: h.id, registered_at: Math.floor(spec.registered_at / 1000), frozen_at: Math.floor(h.frozen_at / 1000), data_end: h.data_end, in_sample: JSON.parse(h.in_sample),
      status: candidate ? (h.adopted_at === null ? 'frozen candidate' : 'adopted strategy') : 'frozen', ...(candidate ? { adopted: h.adopted_at !== null, fill: spec.fill, windows_viewed: spec.windows_viewed } : {}), already_frozen: true, note: 'This statement and spec were frozen before; nothing was run again and nothing changed.' }; };
  async function freezeCandidate({ statement, ...args }) {
    const text = statementOf(statement), rule = checkConditions(args.rule), costs = checkCosts(args);
    const { spec_sha256: id, registered_at } = register.register({ type: 'candidate', statement: text, code_version: FINDER_VERSION, fill: FILL, series: only(args, SERIES_KEYS), rule, costs, split: only(args, SPLIT_KEYS) });
    if (stored(id)) return again(stored(id));
    const mark = register.views.mark();   // views up to here were made before this spec's own data is read
    const { result: back, set, split } = await candidateRun(args), bars = set.frame.bars, pins = set.loaded.map(pinOf);
    const viewed = name => { const from = bars[split[name][0]].time, to = bars[split[name].at(-1) + 1].time; return pins.some(p => register.views.before(p.series_id, from, to, mark)) ? VIEW_LABELS.viewed : VIEW_LABELS.unviewed; };
    const windows_viewed = { train: viewed('train'), validation: viewed('validation'), holdout: viewed('test') };
    const saved = { type: 'candidate', candidate_id: back.id, code_version: back.code_version, fill: FILL, series: only(args, SERIES_KEYS), series_id: back.series_id, rule: back.rule, costs, split: only(args, SPLIT_KEYS), windows: back.windows, trials: back.trials, data: [back.data?.content_hash, ...back.signals.map(x => x.content_hash)].filter(Boolean), pins, registered_at, windows_viewed };
    const inSample = { train: back.kpis.train, validation: back.kpis.validation, holdout: back.kpis.holdout, deflated_sharpe: back.deflated_sharpe, sharpe_ci95: back.sharpe_ci95, random_entry_percentile: back.random_entry_percentile, clears_checks: back.clears_checks, trials: back.trials };
    db.prepare('INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample) VALUES (?, ?, ?, ?, ?, ?)').run(id, text, JSON.stringify(saved), now(), back.latest_bar, JSON.stringify(inSample));
    return { kind: 'hypothesis', spec: 'candidate', id, statement: text, series_id: back.series_id, rule: back.text, candidate_id: back.id, spec_sha256: id, registered_at: Math.floor(registered_at / 1000), frozen_at: Math.floor(now() / 1000), data_end: back.latest_bar, in_sample: inSample, status: 'frozen candidate', adopted: false, fill: FILL, windows_viewed,
      note: `Frozen as written: the rule, its costs and its numbers cannot change. ${REGISTERED} A window marked ${VIEW_LABELS.viewed} had been read on this desk before the freeze, so its numbers are not a clean test; only bars after the freeze are. It is still a candidate. ${NOT_A_STRATEGY} The owner adopts it with: node web/research/series/adopt-spec.mjs ${id}. grade_hypothesis judges it only on bars after the freeze, and refuses if the bars it was frozen on have changed.` };
  }
  // The bars a spec was frozen on, read again: the same bars, or no grade. A spec frozen before pins were kept cannot
  // be checked, and says so.
  const UNVERIFIED = ' Frozen before the bars a spec was chosen on were pinned, so its history cannot be checked against today\'s (unverified_legacy).';
  const checked = (pins, loaded) => { if (!Array.isArray(pins)) return 'unverified_legacy'; checkPins(pins, loaded); return 'verified'; };
  async function gradeCandidate(h, spec) {
    const conditions = checkConditions(spec.rule), costs = checkCosts(spec.costs), set = await frameFor({ ...spec.series, days: daysFor(spec.pins ?? [], spec.series.days ?? 1825, now()) }, conditions.map(c => c.series).filter(Boolean)), bars = set.frame.bars, data_check = checked(spec.pins, set.loaded);
    const run = returns(bars, set.frame.signal(conditions), costs), after = bars.slice(1).map((_, j) => j).filter(j => bars[j].time >= h.data_end), k = kpis(bars, run.r, run.pos, after);   // intervals that end after the last bar seen at the freeze
    const status = !k || after.length < 30 || k.trades < 3 ? 'pending' : 'graded', since = k ? { bars: k.bars, trades: k.trades, sharpe: k.sharpe, return_per_year_pct: k.return_per_year_pct, total_return_pct: k.total_return_pct, max_drawdown_pct: k.max_drawdown_pct, hit_rate: k.hit_rate, pct_time_active: k.pct_time_active } : { bars: 0, trades: 0 };
    const result = { kind: 'hypothesis_grade', spec: 'candidate', id: h.id, statement: h.statement, series_id: set.traded.series_id, rule: describeConditions(conditions, set.traded.symbol), candidate_id: spec.candidate_id, frozen_at: Math.floor(h.frozen_at / 1000), data_end: h.data_end, status, adopted: h.adopted_at !== null, data_check,
      out_of_sample: since, buy_hold: after.length ? buyAndHold(bars, after, costs.side) : null, in_sample: JSON.parse(h.in_sample), firing_today: run.pos.length ? set.frame.signal(conditions).at(-1) === true : false,
      note: `Only bars after the freeze count (after ${new Date(h.data_end * 1000).toISOString().slice(0, 10)}); pending until 30 bars and 3 trades. These bars were never seen when the rule was chosen. ${h.adopted_at === null ? `Still a candidate. ${NOT_A_STRATEGY}` : 'Adopted by the owner.'}${data_check === 'verified' ? '' : UNVERIFIED}${caution(set)}` };
    recordGrade(db, { id: h.id, rows: after.map(j => bars[j]), status, at: now() });
    db.prepare('UPDATE hypotheses SET last_grade=?, graded_at=? WHERE id=?').run(JSON.stringify({ status, out_of_sample: since }), now(), h.id);
    return result;
  }
  async function freeze({ statement, rule, horizon = 5, threshold_pct = 0, direction = 'up', min_samples = 20, ...spec } = {}) {
    if (Array.isArray(rule) && rule.some(c => c?.transform)) return freezeCandidate({ statement, rule, ...spec });
    const text = statementOf(statement), conds = checkRule(rule);
    const saved = { asset: spec.asset ?? null, kind: spec.kind ?? null, interval: spec.interval ?? '1d', source: spec.source ?? null, series_id: spec.series_id ?? null, rule: conds, horizon, threshold_pct, direction, min_samples };
    const { spec_sha256: id, registered_at } = register.register({ type: 'hit_rate', statement: text, ...saved, days: spec.days ?? null });
    if (stored(id)) return again(stored(id));
    const s = await rowsFor(spec), inSample = scoreRule(s.rows, { rule: conds, horizon, threshold_pct, direction });
    register.countTrials({ series_id: s.series_id, tool: 'series_score_rule', trials: 1, what: { rule: conds, horizon, threshold_pct, direction } });
    db.prepare('INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample) VALUES (?, ?, ?, ?, ?, ?)').run(id, text, JSON.stringify({ ...saved, pins: [pinOf(s)], registered_at }), now(), s.rows.at(-1).time, JSON.stringify({ train: inSample.train, holdout: inSample.holdout }));
    return { kind: 'hypothesis', id, statement: text, series_id: s.series_id, rule: describeRule(conds), horizon, threshold_pct, direction, spec_sha256: id, registered_at: Math.floor(registered_at / 1000), frozen_at: Math.floor(now() / 1000), data_end: s.rows.at(-1).time, in_sample: { train: inSample.train, holdout: inSample.holdout }, status: 'frozen',
      note: `Frozen as written: the rule and its in-sample numbers cannot change. ${REGISTERED} grade_hypothesis judges it only on bars after the freeze and data_end whose outcome is complete, and refuses if the bars it was frozen on have changed.` };
  }

  async function grade({ id } = {}) {
    const h = db.prepare('SELECT * FROM hypotheses WHERE id=?').get(String(id ?? ''));
    if (!h) throw new Error('No such hypothesis; list_hypotheses shows them');
    const spec = JSON.parse(h.spec);
    if (spec.type === 'candidate') return gradeCandidate(h, spec);
    const s = await load(spec.series_id ? { series_id: spec.series_id } : { asset: spec.asset, kind: spec.kind, interval: spec.interval, source: spec.source ?? undefined, days: daysFor(spec.pins ?? [], 1825, now()) }), data_check = checked(spec.pins, [s]);
    const intervalSeconds = { '1h': 3600, '4h': 14400, '1d': 86400, '1wk': 604800 }[s.interval ?? spec.interval];
    if (!intervalSeconds) throw new Error('Cannot grade without a known bar interval');
    const gradeTime = now() / 1000, f = features(s.rows), fwd = forward(s.rows, spec.horizon), after = s.rows.map((r, i) => i).filter(i => { const signal = s.rows[i], outcome = s.rows[i + spec.horizon]; return signal.time > Math.max(h.data_end, h.frozen_at / 1000) && outcome && Number.isFinite(fwd[i]) && outcome.time + intervalSeconds <= gradeTime && (!Number.isFinite(signal.available_at) || signal.available_at <= gradeTime) && (!Number.isFinite(outcome.available_at) || outcome.available_at <= gradeTime); });
    const ok = x => (spec.direction === 'down' ? x < -spec.threshold_pct : x > spec.threshold_pct);
    // A fire closer than the horizon to a counted one shares part of its outcome, so it is not a new observation.
    const firing = after.filter(i => fires(f[i], spec.rule)), fired = [];
    for (const i of firing) if (!fired.length || i >= fired.at(-1) + spec.horizon) fired.push(i);
    const base = after.length ? after.filter(i => ok(fwd[i])).length / after.length : null, hits = fired.filter(i => ok(fwd[i])).length;
    const rate = fired.length ? hits / fired.length : null, z = fired.length && base > 0 && base < 1 ? (rate - base) / Math.sqrt(base * (1 - base) / fired.length) : null;
    const status = fired.length < spec.min_samples ? 'pending' : z === null ? 'inconclusive' : rate > base && z > 1.64 ? 'supported' : rate > base ? 'inconclusive' : 'not_supported';
    const result = { kind: 'hypothesis_grade', id: h.id, statement: h.statement, series_id: s.series_id, rule: describeRule(spec.rule), frozen_at: Math.floor(h.frozen_at / 1000), data_end: h.data_end, graded_at: Math.floor(now() / 1000),
      out_of_sample: { bars: after.length, fires: fired.length, overlapping_fires_skipped: firing.length - fired.length, hit_rate: round(rate), base_rate: round(base), lift: rate !== null && base ? round(rate / base, 3) : null, z: round(z, 2), mean_pct: round(fired.length ? fired.reduce((n, i) => n + fwd[i], 0) / fired.length : null, 3) },
      in_sample: JSON.parse(h.in_sample), status, data_check, min_samples: spec.min_samples,
      note: `Only bars after the freeze and data_end with a complete ${spec.horizon}-bar outcome count; each outcome is delayed by one full bar interval. Where provider availability times are recorded they must be no later than grading; missing publication and revision times cannot establish point-in-time availability. Supported means the out-of-sample hit rate beats the base rate with z above 1.64 (one-sided 5%) on at least ${spec.min_samples} fires. A fire within ${spec.horizon} bars of a counted one is skipped, so no two counted outcomes overlap.${data_check === 'verified' ? '' : UNVERIFIED}` };
    recordGrade(db, { id: h.id, rows: after.map(i => s.rows[i]), status, at: now() });
    db.prepare('UPDATE hypotheses SET last_grade=?, graded_at=? WHERE id=?').run(JSON.stringify({ status, out_of_sample: result.out_of_sample }), now(), h.id);
    return result;
  }
  const list = () => ({ kind: 'hypotheses', hypotheses: db.prepare('SELECT id, statement, spec, frozen_at, data_end, last_grade, graded_at, adopted_at FROM hypotheses ORDER BY frozen_at DESC LIMIT 50').all()
    .map(h => { const spec = JSON.parse(h.spec), candidate = spec.type === 'candidate';
      return { id: h.id, statement: h.statement, rule: candidate ? describeConditions(spec.rule, spec.series_id) : describeRule(spec.rule), frozen_at: Math.floor(h.frozen_at / 1000), last_grade: h.last_grade ? JSON.parse(h.last_grade) : null, graded_at: h.graded_at ? Math.floor(h.graded_at / 1000) : null,
        ...(candidate ? { spec: 'candidate', candidate_id: spec.candidate_id, status: h.adopted_at === null ? 'frozen candidate' : 'adopted strategy', adopted_at: h.adopted_at === null ? null : Math.floor(h.adopted_at / 1000) } : {}) }; }) });

  const seriesArgs = { series_id: { type: 'string', maxLength: 120 }, asset: { type: 'string', maxLength: 32 }, kind: { type: 'string', enum: ['crypto', 'perp', 'fx', 'rate', 'equity'] }, interval: { type: 'string', enum: ['1h', '4h', '1d', '1wk'] }, days: { type: 'integer', minimum: 120, maximum: 3650 }, source: { type: 'string', enum: ['coinbase', 'binance'] } };
  const label = { horizon: { type: 'integer', minimum: 1, maximum: 120, description: 'bars ahead; default 5' }, threshold_pct: { type: 'number', minimum: 0, maximum: 100 }, direction: { type: 'string', enum: ['up', 'down'] } };
  const rule = { type: 'array', minItems: 1, maxItems: 2, items: { type: 'object', properties: { feature: { type: 'string', enum: Object.keys(FEATURES) }, op: { type: 'string', enum: ['<=', '>'] }, value: { type: 'number' } }, required: ['feature', 'op', 'value'], additionalProperties: false } };
  const featureText = Object.entries(FEATURES).map(([k, v]) => `${k} (${v})`).join(', ');
  const date = { type: 'string', pattern: '^\\d{4}-\\d{2}-\\d{2}$' };
  const finder = { signals: { type: 'array', maxItems: 4, items: { type: 'string', maxLength: 120 }, description: 'other series a condition may use: any get_series asset (DE10Y, V2TX, DGS10, ETH) or a stored series_id' },
    window: { type: 'integer', minimum: 5, maximum: 365, description: 'bars each transform looks back; default 30' }, holdout_pct: { type: 'number', minimum: 5, maximum: 50, description: 'last share of bars kept as the final, out-of-sample window; default 20' }, validation_pct: { type: 'number', minimum: 5, maximum: 40, description: 'share of bars before the final window on which rules are ranked; default 20' },
    test_from: date, test_to: date, train_from: date, exclude: { type: 'array', maxItems: 5, items: schema({ from: date, to: date }, ['from', 'to']), description: 'date ranges left out of training' },
    fee_bps: { type: 'number', minimum: 0, maximum: 200 }, slippage_bps: { type: 'number', minimum: 0, maximum: 200 }, funding_bps_per_day: { type: 'number', minimum: -100, maximum: 100 }, borrow_bps_per_year: { type: 'number', minimum: 0, maximum: 5000 }, side: { type: 'string', enum: ['long', 'short'] } };
  const condition = { type: 'object', properties: { feature: { type: 'string', enum: Object.keys(FEATURES) }, series: { type: 'string', maxLength: 120 }, transform: { type: 'string', enum: Object.keys(TRANSFORMS) }, window: finder.window, fast: { type: 'integer', minimum: 1, maximum: 364 }, changes: { type: 'string', enum: [...CHANGES], description: 'how volatility, rsi or sma_diff measure change: percent (the default for a price) or difference (the default for a rate)' }, op: { type: 'string', enum: ['<=', '>'] }, value: { type: 'number' } }, required: ['op', 'value'], additionalProperties: false };
  const transformText = Object.keys(TRANSFORMS).join(', ');
  const tools = () => [
    { name: 'series_label_stats', description: 'Base rate of a forward move for any series (asset+kind or a stored series_id): how often the close rose (or fell) more than threshold_pct over horizon bars, overall, train and holdout. The number a rule must beat. A rule search or score reports it already; call this only when the base rate itself is the question.', inputSchema: schema({ ...seriesArgs, ...label }), handler: seriesLabelStats },
    { name: 'series_score_rule', description: `Score a one- or two-condition rule on a series against its base rate, train and holdout, and whether it fires now. Features: ${featureText}.`, inputSchema: schema({ ...seriesArgs, ...label, rule }, ['rule']), handler: seriesScoreRule },
    { name: 'series_rule_search', description: `Search candidate rules on a series: one or two conditions joined by AND, each a transform (${transformText}; over window bars) of the traded series or of a series in signals, against a threshold. Thresholds come from the training window; rules are ranked on the validation window by net Sharpe (objective sharpe, the default) or total_return; the final window (the last holdout_pct, or test_from/test_to) is only reported, and its holdout numbers are the out-of-sample ones. A position is held while the rule is true, taken one bar after the signal, with fee_bps (default 10) and slippage_bps (default 5) on every change. Returns candidates, never strategies: for each family of near-duplicate rules its best member, with an id, KPIs on train, validation and holdout beside buy and hold, how many rules were tried, a deflated Sharpe that counts them, a 95% interval for the holdout Sharpe, its percentile against random entries, clears_checks, and firing_today. Report the trial count and the holdout numbers; never call a candidate a strategy. objective lift runs the older hit-rate search instead (horizon, threshold_pct, direction). Needs 250+ rows.`,
      inputSchema: schema({ ...seriesArgs, ...label, ...finder, transforms: { type: 'array', minItems: 1, maxItems: 6, items: { type: 'string', enum: Object.keys(TRANSFORMS) } }, objective: { type: 'string', enum: [...OBJECTIVES, 'lift'] }, cleaning: { type: 'string', enum: ['drop', 'keep'], description: 'drop (default): judge only bars where every searched series has a value; keep: all bars, a missing value means the rule does not fire' }, top: { type: 'integer', minimum: 1, maximum: 10 } }), handler: seriesRuleSearch },
    { name: 'series_backtest', description: 'Paper backtest of a rule on a series: enter at the next close after a signal, hold N bars, no overlap, fees each side; trades, win rate, total return, CAGR and max drawdown beside buy and hold, with the equity curve, and the same figures for the last 30% of the bars alone (`holdout`), which a lift rule search never ranked on. Defaults: five years of daily bars, hold 5, 10 bp fees each side, long; RSI is 14 bars. Run with the defaults and state them instead of asking. A rule from series_rule_search (conditions with series, transform, window, op, value) is backtested as a candidate instead: held while the rule is true, taken one bar after the signal, with fee_bps and slippage_bps on every change, KPIs for the whole period, train, validation and holdout (the out-of-sample window), a deflated Sharpe (pass trials, the number of rules the search tried), a 95% interval for the holdout Sharpe, its percentile against random entries, and the equity curve beside buy and hold. Volatility and percentile are in percent, so a rule quoted as a fraction (0.0133) is 1.33 here; changes: percent on a condition measures a rate by relative changes.', inputSchema: schema({ ...seriesArgs, ...finder, rule: { type: 'array', minItems: 1, maxItems: 2, items: condition }, hold: { type: 'integer', minimum: 1, maximum: 120 }, trials: { type: 'integer', minimum: 1, maximum: 1000000, description: 'rules tried by the search this rule came from; default 1' } }, ['rule']), handler: seriesBacktest },
    { name: 'series_regimes', description: 'Split a series into trend (above or below its 50-bar mean) by volatility (above or below its median) regimes: time in each, forward returns in each, and the current regime.', inputSchema: schema({ ...seriesArgs, horizon: label.horizon }), handler: seriesRegimes },
    { name: 'correlation_study', description: 'Correlate two series\' daily returns (each asset+kind or series_id): full-period correlation, beta of A on B, a rolling correlation line, and lead-lag correlations for B moving 1–5 days before or after A.', inputSchema: schema({ a: schema(seriesArgs), b: schema(seriesArgs), window: { type: 'integer', minimum: 10, maximum: 250 }, days: { type: 'integer', minimum: 60, maximum: 3650 } }, ['a', 'b']), handler: correlationStudy },
    { name: 'freeze_hypothesis', description: 'Freeze a hypothesis: a statement plus a rule on a series, horizon and threshold, stored with its in-sample numbers and the last bar it saw. Only when the person asks to save or freeze one. Translate the stated condition into the rule yourself (a 5% weekly drop is ret_5 <= -5; oversold is rsi_14 <= 30), default horizon 5 bars, and freeze it; ask only when the statement gives no condition. A candidate rule from series_rule_search (conditions with transform) is frozen as a candidate spec with its costs, windows and trials: it stays a candidate until the owner adopts it outside the chat, which no tool can do.', inputSchema: schema({ statement: { type: 'string', maxLength: 500 }, ...seriesArgs, ...label, ...finder, rule: { type: 'array', minItems: 1, maxItems: 2, items: condition }, trials: { type: 'integer', minimum: 1, maximum: 1000000 }, min_samples: { type: 'integer', minimum: 5, maximum: 500 } }, ['statement', 'rule']), handler: freeze },
    { name: 'grade_hypothesis', description: 'Grade a frozen hypothesis on data after its freeze only: fires, out-of-sample hit rate against the base rate, z-score, and a status of pending, supported, inconclusive or not supported. A frozen candidate spec is graded on bars after its freeze: trades, Sharpe, return and drawdown beside buy and hold.', inputSchema: schema({ id: { type: 'string', maxLength: 64 } }, ['id']), handler: grade },
    { name: 'list_hypotheses', description: 'List frozen hypotheses with their rule and last grade.', inputSchema: schema({}), handler: list },
  ];
  return { tools, freeze, grade, list };
}
