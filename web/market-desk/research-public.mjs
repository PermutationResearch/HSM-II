// Only a deliberately exported aggregate report may cross the public MCP boundary.
import { readFileSync } from 'node:fs';
import { researchFingerprint } from './research-forward.mjs';
import { forwardPath } from './research-forward-file.mjs';
import { validResearchRule, RESEARCH_RULES } from './research-rules.mjs';

const number = value => Number.isFinite(value) ? value : null;
const stats = value => ({ trades: number(value?.trades), mean_return_pct: number(value?.mean_return_pct), win_rate: number(value?.win_rate), max_drawdown_pct: number(value?.max_drawdown_pct) });
const cleanRule = rule => rule.conditions ? { conditions: rule.conditions.map(c => ({ feature: c.feature, op: c.op, value: c.value })) } : { feature: rule.feature, op: rule.op, value: rule.value };
const cleanCandidate = candidate => ({ id: Number.isInteger(candidate.id) ? candidate.id : null, rule: cleanRule(candidate.rule), train: stats(candidate.train), holdout: stats(candidate.holdout) });
export function readPublicResearch(path, { now = Date.now() / 1000 } = {}) {
  let report;
  try {
    const text = readFileSync(path, 'utf8');
    if (Buffer.byteLength(text) > 65536) throw new Error('report exceeds 64 KB');
    report = JSON.parse(text);
  } catch (error) {
    if (error.code === 'ENOENT') return { status: 'unavailable', reason: 'No public research report has been exported.' };
    return { status: 'unavailable', reason: 'Public research report cannot be read.' };
  }
  if (report?.schema !== 'market-desk-research/v1' || !['exploratory', 'insufficient_data'].includes(report.status)
      || !/^[A-Z0-9.\-]{1,16}$/.test(report.symbol) || !report.interval || !report.coverage || !report.baseline)
    return { status: 'unavailable', reason: 'Public research report has an invalid schema.' };
  const rule = report.selection?.rule;
  const validRule = validResearchRule(rule);
  if (report.status === 'exploratory' && !validRule) return { status: 'unavailable', reason: 'Public research rule is invalid.' };
  const published = { schema: 'market-desk-research/v1', status: report.status, forward_status: 'not_started', symbol: report.symbol, generated_at: number(report.generated_at),
    interval: { from: number(report.interval.from), to: number(report.interval.to), split: number(report.interval.split), horizon_seconds: number(report.interval.horizon_seconds), ...(Number.isSafeInteger(report.interval.embargo_seconds) && report.interval.embargo_seconds >= 0 ? { embargo_seconds: report.interval.embargo_seconds } : {}) },
    coverage: { pool_observations: number(report.coverage.pool_observations), eligible_samples: number(report.coverage.eligible_samples),
      training_samples: number(report.coverage.training_samples), holdout_samples: number(report.coverage.holdout_samples), assumed_fee_trades: number(report.coverage.assumed_fee_trades),
      excluded: Object.fromEntries(['gate', 'missing_exit', 'risk', 'malformed'].map(k => [k, number(report.coverage.excluded?.[k])])) },
    selection: report.status === 'exploratory' && validRule ? cleanCandidate(report.selection) : null,
    catalog: Array.isArray(report.catalog) ? report.catalog.filter(c => Number.isInteger(c?.id) && c.id >= 0 && c.id < RESEARCH_RULES.length && validResearchRule(c.rule) && JSON.stringify(c.rule) === JSON.stringify(RESEARCH_RULES[c.id])).slice(0, 10).map(cleanCandidate) : [],
    feature_coverage: { pool_quote_gap_bps: 'available', virtual_usd_reserve: report.feature_coverage?.virtual_usd_reserve === 'available' ? 'available' : 'not available in this export', buy_sell_flow: { available_samples: number(report.feature_coverage?.buy_sell_flow?.available_samples), basis: 'estimated observed swap legs, sampled chain' }, concentration: 'unavailable: no point-in-time concentration feature recorded' },
    baseline: { train: stats(report.baseline.train), holdout: stats(report.baseline.holdout) },
    method: { candidates_tested: Number.isInteger(report.method?.candidates_tested) && report.method.candidates_tested <= RESEARCH_RULES.length ? report.method.candidates_tested : 10, min_training_trades: 10, starting_cash_usd: 100000, position_pct: 5,
      fill_model: 'single-range-constant-L/v1', thelma_veto: 'not applied; public market data only',
      execution: 'independent hypothetical round trips; one-hour horizon, no shared portfolio; drawdown is a fixed-$100k cumulative-P&L proxy',
      limitations: 'Pool fees and modeled price impact included; tick crossings, gas, latency and execution are not modeled. Holdout is exploratory if inspected repeatedly. No live performance is established.' } };
  published.forward = readForward(path, published, now);
  published.catalog = published.catalog.map(candidate => ({ ...candidate, forward: readForward(path, { ...published, selection: candidate }, now) }));
  published.forward_status = published.forward.status;
  return published;
}

function readForward(path, report, now) {
  const fingerprint = researchFingerprint(report);
  if (!fingerprint) return { status: 'not_started' };
  let snapshot;
  try { snapshot = JSON.parse(readFileSync(forwardPath(path), 'utf8')); } catch { return { status: 'not_started' }; }
  if (snapshot.schema === 'research-forward/v2') snapshot = Array.isArray(snapshot.signals) ? snapshot.signals.find(item => item.fingerprint === fingerprint) : null;
  else if (snapshot.schema !== 'research-forward/v1') return { status: 'not_started' };
  if (!snapshot || snapshot.fingerprint !== fingerprint
      || !Number.isFinite(snapshot.started_at) || !Number.isFinite(snapshot.last_checked_at)
      || snapshot.started_at > snapshot.last_checked_at || snapshot.last_checked_at > now + 60) return { status: 'not_started' };
  const counters = ['checked', 'firing', 'skipped', 'closed', 'wins', 'gaps', 'assumed_fee_trades'];
  if (counters.some(k => !Number.isSafeInteger(snapshot[k]) || snapshot[k] < 0) || !Number.isFinite(snapshot.total_return_pct)
      || snapshot.firing > snapshot.checked || snapshot.wins > snapshot.closed) return { status: 'not_started' };
  return { status: now - snapshot.last_checked_at > 300 ? 'stale' : 'monitoring', started_at: snapshot.started_at,
    last_checked_at: snapshot.last_checked_at, checked: snapshot.checked, firing: snapshot.firing, skipped: snapshot.skipped,
    closed: snapshot.closed, wins: snapshot.wins, gaps: snapshot.gaps, last_signal_at: number(snapshot.last_signal_at), assumed_fee_trades: snapshot.assumed_fee_trades, pending: snapshot.pending === true,
    last_signal: ['waiting_for_new_data', 'unavailable', 'firing', 'not_firing'].includes(snapshot.last_signal) ? snapshot.last_signal : 'unavailable',
    mean_return_pct: snapshot.closed ? snapshot.total_return_pct / snapshot.closed : null };
}

