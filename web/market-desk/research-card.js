const content = document.getElementById('research-content');
const status = document.getElementById('research-status');
const text = (tag, value, className) => { const el = document.createElement(tag); el.textContent = value; if (className) el.className = className; return el; };
const count = value => Number.isFinite(value) ? String(value) : '—';
const percent = value => Number.isFinite(value) ? `${value.toFixed(2)}%` : '—';
const date = value => Number.isFinite(value) ? new Date(value * 1000).toLocaleString() : '—';

export function renderResearch(report) {
  content.replaceChildren();
  if (!report || report.status === 'unavailable') {
    status.textContent = 'Unavailable';
    content.append(text('p', 'No public research report is available yet.', 'research-note'));
    return;
  }
  status.textContent = report.status === 'insufficient_data' ? 'Insufficient history' : 'Exploratory';
  const selection = report.selection, forward = report.forward || { status: 'not_started' };
  const rule = selection?.rule;
  const explain = c => c.feature === 'estimated_flow_15m_usd' ? `estimated 15m net flow ${c.op} $${c.value.toLocaleString()}` : c.feature === 'virtual_usd_reserve' ? `virtual USD reserve ${c.op} $${c.value.toLocaleString()}` : `pool / quote gap ${c.op} ${c.value} bps`;
  const label = rule ? (rule.conditions ?? [rule]).map(explain).join(' AND ') : null;
  content.append(text('p', rule ? `${report.symbol} · ${label}` : `${report.symbol} · No rule selected`, 'research-rule'));
  content.append(text('p', rule ? `One-hour simulated round trips. Selected rule: ${count(selection.train?.trades)} training trades and ${count(selection.holdout?.trades)} holdout trades.` : 'At least 10 matching training trades are required to select a rule.', 'research-note'));
  const stats = document.createElement('dl'); stats.className = 'research-stats';
  for (const [label, value] of [
    ['Training samples', count(report.coverage?.training_samples)],
    ['Holdout samples', count(report.coverage?.holdout_samples)],
    ['Holdout mean per trade', percent(selection?.holdout?.mean_return_pct)],
    ['Holdout drawdown proxy', percent(selection?.holdout?.max_drawdown_pct)],
    ['Forward closed trades', count(forward.closed)],
    ['Forward mean per trade', percent(forward.mean_return_pct)],
  ]) { const item = document.createElement('div'); item.append(text('dt', label), text('dd', value)); stats.append(item); }
  content.append(stats);
  const signal = { firing: 'Firing at last sample', not_firing: 'Not firing at last sample', unavailable: 'Data unavailable at last sample', waiting_for_new_data: 'Waiting for new observations' }[forward.last_signal] || 'Waiting for an eligible rule';
  const f = forward.status === 'not_started' ? 'Forward monitoring has not started.' : `Forward ${forward.status} · ${signal} · ${count(forward.closed)} closed · ${count(forward.wins)} wins · ${count(forward.assumed_fee_trades)} assumed-fee trades · ${count(forward.skipped)} skipped · ${count(forward.gaps)} monitoring gaps · last sample ${date(forward.last_signal_at)} · last check ${date(forward.last_checked_at)}.`;
  content.append(text('p', f, 'research-note'));
  if (report.catalog?.length) {
    const details = document.createElement('details'); details.className = 'research-detail';
    details.append(text('summary', `Candidate catalog · ${report.catalog.length} ${report.catalog.length === 1 ? "rule" : "rules"}`));
    const list = document.createElement('ol');
    for (const candidate of report.catalog) {
      const description = (candidate.rule.conditions ?? [candidate.rule]).map(explain).join(' AND ');
      list.append(text('li', `${description} · ${count(candidate.train.trades)} training / ${count(candidate.holdout.trades)} holdout trades · holdout mean ${percent(candidate.holdout.mean_return_pct)} · drawdown proxy ${percent(candidate.holdout.max_drawdown_pct)} · forward ${candidate.forward?.status === 'monitoring' ? (candidate.forward.last_signal || 'waiting') : (candidate.forward?.status || 'not started')}`));
    }
    details.append(list, text('p', 'Each saved candidate is monitored separately while the collector runs.')); content.append(details);
  }
  content.append(text('p', `Flow is estimated observed swap legs; ${count(report.feature_coverage?.buy_sell_flow?.available_samples)} samples have recorded flow. Concentration is unavailable. Virtual reserve is modeled liquidity, not total pool value.`, 'research-detail'));
  content.append(text('p', `Coverage: ${count(report.coverage?.eligible_samples)} eligible of ${count(report.coverage?.pool_observations)} pool observations; ${count(report.coverage?.assumed_fee_trades)} trades used assumed or unreported fees. Report generated ${date(report.generated_at)}.`, 'research-detail'));
  content.append(text('p', 'Independent paper trades; fees and modeled impact included. Drawdown is a fixed-$100k cumulative-P&L proxy; gas, latency, tick crossings and live execution are not modeled. Repeatedly reviewed holdout results are exploratory.', 'research-detail'));
}
async function refresh() {
  try { const response = await fetch('/api/research-report', { cache: 'no-store' }); if (!response.ok) throw new Error('unavailable'); renderResearch(await response.json()); }
  catch { renderResearch(null); }
}
refresh();
setInterval(() => { if (!document.hidden) refresh(); }, 30_000);
