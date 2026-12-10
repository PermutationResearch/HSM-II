// Series research tools (2026-11-08): base rates, rule scoring, a rule search, backtests, regimes and correlation over
// any series the series desk can load, and hypotheses frozen with their rule and graded later only on data that
// arrived after the freeze. Hypotheses live in the series database in the workspace home.
import { randomUUID } from 'node:crypto';
import { FEATURES, MIN_ROWS, backtest, checkRule, correlation, describeRule, features, fires, forward, labelStats, regimes, ruleSearch, scoreRule } from './series-compute.mjs';

const round = (v, d = 4) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);

export function createSeriesResearch({ load, db, now = () => Date.now() }) {
  db.exec(`CREATE TABLE IF NOT EXISTS hypotheses (id TEXT PRIMARY KEY, statement TEXT NOT NULL, spec TEXT NOT NULL, frozen_at INTEGER NOT NULL, data_end INTEGER NOT NULL, in_sample TEXT NOT NULL, last_grade TEXT, graded_at INTEGER)`);
  async function rowsFor(args, min = MIN_ROWS) {
    const s = await load(args);
    if (s.rows.length < min) throw new Error(`${s.series_id} has ${s.rows.length} rows; studies need at least ${min} (thin data). Backfill more history or use a longer days.`);
    return s;
  }
  const head = s => ({ series_id: s.series_id, symbol: s.symbol, interval: s.interval, source: s.source, stored: s.stored, rows: s.rows.length, from: s.rows[0]?.time, to: s.rows.at(-1)?.time, observed_at: Math.floor(now() / 1000) });
  const overlap = h => (h > 1 ? `Outcomes over ${h} bars overlap from one bar to the next, so samples are not independent.` : '');

  async function seriesLabelStats(args = {}) { const s = await rowsFor(args); return { kind: 'series_label_stats', ...head(s), ...labelStats(s.rows, args), note: `Base rate of the forward move on every bar, split by time (first 70% train); training outcomes crossing into holdout are excluded. ${overlap(args.horizon ?? 5)}` }; }
  async function seriesScoreRule(args = {}) { const s = await rowsFor(args); return { kind: 'series_rule_score', ...head(s), ...scoreRule(s.rows, args), note: `Hit rate when the rule fires against the base rate in the same period; lift = hit rate / base rate. Training outcomes crossing into holdout are excluded. ${overlap(args.horizon ?? 5)} Features use closes up to the bar; outcomes start after it.` }; }
  async function seriesRuleSearch(args = {}) { const s = await rowsFor(args, 250); const r = ruleSearch(s.rows, args); return { kind: 'series_rule_search', ...head(s), ...r, note: `${r.trials} rules tried and ranked on train lift; read the holdout columns, not train, and expect the best of many to look better than it is. ${overlap(args.horizon ?? 5)}` }; }
  async function seriesBacktest(args = {}) { const s = await rowsFor(args); return { kind: 'series_backtest', ...head(s), ...backtest(s.rows, args), note: 'Paper only: enters at the close after the signal bar, holds a fixed number of bars, no overlapping positions, fees each side as given; no slippage, funding or borrow costs. Past bars, not a forecast. The full-history figures include the first 70% of the bars, which is where series_rule_search picks its rules: for a rule that came from a search, report `holdout` (the last 30%) and say how many rules the search tried.' }; }
  async function seriesRegimes(args = {}) { const s = await rowsFor(args); return { kind: 'series_regimes', ...head(s), ...regimes(s.rows, args), note: 'Regimes from the close against its 50-bar mean and 20-bar volatility against its median over the whole series (that median uses later data, so the labels are descriptive, not tradable).' }; }
  async function correlationStudy({ a, b, window = 30, days = 730 } = {}) {
    if (!a?.asset && !a?.series_id) throw new Error('a needs asset (and kind) or series_id');
    if (!b?.asset && !b?.series_id) throw new Error('b needs asset (and kind) or series_id');
    const [sa, sb] = await Promise.all([load({ days, ...a }), load({ days, ...b })]);
    const r = correlation(sa.rows, sb.rows, { window: Math.min(Math.max(window, 10), 250) });
    if (r.shared_points < 40) throw new Error(`only ${r.shared_points} shared days between ${sa.series_id} and ${sb.series_id}`);
    return { kind: 'correlation_study', a: head(sa), b: head(sb), observed_at: Math.floor(now() / 1000), ...r, note: 'Daily log returns matched by UTC day using the last available observation of each series per day; the latest day can be incomplete and market close times may differ. A 24/7 series and a business-day series share only business days. Lag k pairs A with B k shared days earlier, so a high positive-lag value means B moved first. Correlation is not causation and shifts over time (see the rolling line).' };
  }

  async function freeze({ statement, rule, horizon = 5, threshold_pct = 0, direction = 'up', min_samples = 20, ...spec } = {}) {
    const text = String(statement ?? '').trim();
    if (text.length < 10 || text.length > 500) throw new Error('statement must say the hypothesis in 10–500 characters');
    const conds = checkRule(rule), s = await rowsFor(spec), inSample = scoreRule(s.rows, { rule: conds, horizon, threshold_pct, direction });
    const id = randomUUID(), saved = { asset: spec.asset ?? null, kind: spec.kind ?? null, interval: spec.interval ?? '1d', source: spec.source ?? null, series_id: spec.series_id ?? null, rule: conds, horizon, threshold_pct, direction, min_samples };
    db.prepare('INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample) VALUES (?, ?, ?, ?, ?, ?)').run(id, text, JSON.stringify(saved), now(), s.rows.at(-1).time, JSON.stringify({ train: inSample.train, holdout: inSample.holdout }));
    return { kind: 'hypothesis', id, statement: text, series_id: s.series_id, rule: describeRule(conds), horizon, threshold_pct, direction, frozen_at: Math.floor(now() / 1000), data_end: s.rows.at(-1).time, in_sample: { train: inSample.train, holdout: inSample.holdout }, status: 'frozen',
      note: 'Frozen as written: the rule and its in-sample numbers cannot change. grade_hypothesis judges it only on bars after the freeze and data_end whose outcome is complete.' };
  }

  async function grade({ id } = {}) {
    const h = db.prepare('SELECT * FROM hypotheses WHERE id=?').get(String(id ?? ''));
    if (!h) throw new Error('No such hypothesis; list_hypotheses shows them');
    const spec = JSON.parse(h.spec), s = await load(spec.series_id ? { series_id: spec.series_id } : { asset: spec.asset, kind: spec.kind, interval: spec.interval, source: spec.source ?? undefined, days: 1825 });
    const intervalSeconds = { '1h': 3600, '4h': 14400, '1d': 86400, '1wk': 604800 }[s.interval ?? spec.interval];
    if (!intervalSeconds) throw new Error('Cannot grade without a known bar interval');
    const f = features(s.rows), fwd = forward(s.rows, spec.horizon), after = s.rows.map((r, i) => i).filter(i => s.rows[i].time > Math.max(h.data_end, h.frozen_at / 1000) && Number.isFinite(fwd[i]) && s.rows[i + spec.horizon].time + intervalSeconds <= now() / 1000);
    const ok = x => (spec.direction === 'down' ? x < -spec.threshold_pct : x > spec.threshold_pct);
    // A fire closer than the horizon to a counted one shares part of its outcome, so it is not a new observation.
    const firing = after.filter(i => fires(f[i], spec.rule)), fired = [];
    for (const i of firing) if (!fired.length || i >= fired.at(-1) + spec.horizon) fired.push(i);
    const base = after.length ? after.filter(i => ok(fwd[i])).length / after.length : null, hits = fired.filter(i => ok(fwd[i])).length;
    const rate = fired.length ? hits / fired.length : null, z = fired.length && base > 0 && base < 1 ? (rate - base) / Math.sqrt(base * (1 - base) / fired.length) : null;
    const status = fired.length < spec.min_samples ? 'pending' : z === null ? 'inconclusive' : rate > base && z > 1.64 ? 'supported' : rate > base ? 'inconclusive' : 'not_supported';
    const result = { kind: 'hypothesis_grade', id: h.id, statement: h.statement, series_id: s.series_id, rule: describeRule(spec.rule), frozen_at: Math.floor(h.frozen_at / 1000), data_end: h.data_end, graded_at: Math.floor(now() / 1000),
      out_of_sample: { bars: after.length, fires: fired.length, overlapping_fires_skipped: firing.length - fired.length, hit_rate: round(rate), base_rate: round(base), lift: rate !== null && base ? round(rate / base, 3) : null, z: round(z, 2), mean_pct: round(fired.length ? fired.reduce((n, i) => n + fwd[i], 0) / fired.length : null, 3) },
      in_sample: JSON.parse(h.in_sample), status, min_samples: spec.min_samples,
      note: `Only bars after the freeze and data_end with a complete ${spec.horizon}-bar outcome count; each outcome is delayed by one full bar interval. Bar timestamps are used because provider availability times are unavailable. Supported means the out-of-sample hit rate beats the base rate with z above 1.64 (one-sided 5%) on at least ${spec.min_samples} fires. A fire within ${spec.horizon} bars of a counted one is skipped, so no two counted outcomes overlap.` };
    db.prepare('UPDATE hypotheses SET last_grade=?, graded_at=? WHERE id=?').run(JSON.stringify({ status, out_of_sample: result.out_of_sample }), now(), h.id);
    return result;
  }
  const list = () => ({ kind: 'hypotheses', hypotheses: db.prepare('SELECT id, statement, spec, frozen_at, data_end, last_grade, graded_at FROM hypotheses ORDER BY frozen_at DESC LIMIT 50').all()
    .map(h => ({ id: h.id, statement: h.statement, rule: describeRule(JSON.parse(h.spec).rule), frozen_at: Math.floor(h.frozen_at / 1000), last_grade: h.last_grade ? JSON.parse(h.last_grade) : null, graded_at: h.graded_at ? Math.floor(h.graded_at / 1000) : null })) });

  const seriesArgs = { series_id: { type: 'string', maxLength: 120 }, asset: { type: 'string', maxLength: 32 }, kind: { type: 'string', enum: ['crypto', 'perp', 'fx', 'rate', 'equity'] }, interval: { type: 'string', enum: ['1h', '4h', '1d', '1wk'] }, days: { type: 'integer', minimum: 120, maximum: 3650 }, source: { type: 'string', enum: ['coinbase', 'binance'] } };
  const label = { horizon: { type: 'integer', minimum: 1, maximum: 120, description: 'bars ahead; default 5' }, threshold_pct: { type: 'number', minimum: 0, maximum: 100 }, direction: { type: 'string', enum: ['up', 'down'] } };
  const rule = { type: 'array', minItems: 1, maxItems: 2, items: { type: 'object', properties: { feature: { type: 'string', enum: Object.keys(FEATURES) }, op: { type: 'string', enum: ['<=', '>'] }, value: { type: 'number' } }, required: ['feature', 'op', 'value'], additionalProperties: false } };
  const schema = (props, required = []) => ({ type: 'object', properties: props, required, additionalProperties: false });
  const featureText = Object.entries(FEATURES).map(([k, v]) => `${k} (${v})`).join(', ');
  const tools = () => [
    { name: 'series_label_stats', description: 'Base rate of a forward move for any series (asset+kind or a stored series_id): how often the close rose (or fell) more than threshold_pct over horizon bars, overall, train and holdout. The number a rule must beat. A rule search or score reports it already; call this only when the base rate itself is the question.', inputSchema: schema({ ...seriesArgs, ...label }), handler: seriesLabelStats },
    { name: 'series_score_rule', description: `Score a one- or two-condition rule on a series against its base rate, train and holdout, and whether it fires now. Features: ${featureText}.`, inputSchema: schema({ ...seriesArgs, ...label, rule }, ['rule']), handler: seriesScoreRule },
    { name: 'series_rule_search', description: 'Search one- and two-condition threshold rules on a series (feature quantiles, a shallow tree), ranked on train lift with a minimum number of fires and reported on holdout, with how many rules were tried. Needs 250+ rows.', inputSchema: schema({ ...seriesArgs, ...label, top: { type: 'integer', minimum: 1, maximum: 10 } }), handler: seriesRuleSearch },
    { name: 'series_backtest', description: 'Paper backtest of a rule on a series: enter at the next close after a signal, hold N bars, no overlap, fees each side; trades, win rate, total return, CAGR and max drawdown beside buy and hold, with the equity curve, and the same figures for the last 30% of the bars alone (`holdout`), which a rule search never ranked on. Defaults: five years of daily bars, hold 5, 10 bp fees each side, long; RSI is 14 bars. Run with the defaults and state them instead of asking.', inputSchema: schema({ ...seriesArgs, rule, hold: { type: 'integer', minimum: 1, maximum: 120 }, fee_bps: { type: 'number', minimum: 0, maximum: 200 }, side: { type: 'string', enum: ['long', 'short'] } }, ['rule']), handler: seriesBacktest },
    { name: 'series_regimes', description: 'Split a series into trend (above or below its 50-bar mean) by volatility (above or below its median) regimes: time in each, forward returns in each, and the current regime.', inputSchema: schema({ ...seriesArgs, horizon: label.horizon }), handler: seriesRegimes },
    { name: 'correlation_study', description: 'Correlate two series\' daily returns (each asset+kind or series_id): full-period correlation, beta of A on B, a rolling correlation line, and lead-lag correlations for B moving 1–5 days before or after A.', inputSchema: schema({ a: schema(seriesArgs), b: schema(seriesArgs), window: { type: 'integer', minimum: 10, maximum: 250 }, days: { type: 'integer', minimum: 60, maximum: 3650 } }, ['a', 'b']), handler: correlationStudy },
    { name: 'freeze_hypothesis', description: 'Freeze a hypothesis: a statement plus a rule on a series, horizon and threshold, stored with its in-sample numbers and the last bar it saw. Only when the person asks to save or freeze one. Translate the stated condition into the rule yourself (a 5% weekly drop is ret_5 <= -5; oversold is rsi_14 <= 30), default horizon 5 bars, and freeze it; ask only when the statement gives no condition.', inputSchema: schema({ statement: { type: 'string', maxLength: 500 }, ...seriesArgs, ...label, rule, min_samples: { type: 'integer', minimum: 5, maximum: 500 } }, ['statement', 'rule']), handler: freeze },
    { name: 'grade_hypothesis', description: 'Grade a frozen hypothesis on data after its freeze only: fires, out-of-sample hit rate against the base rate, z-score, and a status of pending, supported, inconclusive or not supported.', inputSchema: schema({ id: { type: 'string', maxLength: 64 } }, ['id']), handler: grade },
    { name: 'list_hypotheses', description: 'List frozen hypotheses with their rule and last grade.', inputSchema: schema({}), handler: list },
  ];
  return { tools, freeze, grade, list };
}
