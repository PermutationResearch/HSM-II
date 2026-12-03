import { projectRecords } from '../../research/ui/research-records.mjs';
import { domainProjection, annotateTables } from './composer-domains.mjs';
// UI chart data comes from the full immutable result, never its model digest.
const finite = Number.isFinite;
const text = value => typeof value === 'string' ? value : '';
const notes = payload => typeof payload.note === 'string' && payload.note ? [payload.note.slice(0, 1200)] : [];
const timeOf = row => {
  const value = row?.time ?? row?.at ?? row?.timestamp;
  if (finite(value)) return value;
  const parsed = typeof value === 'string' ? Date.parse(value) / 1000 : NaN;
  return finite(parsed) ? parsed : null;
};
const currency = payload => text(payload.currency) || text(payload.unit) || /(?:-|_)?(USDT|USDC|USD)$/.exec(text(payload.symbol))?.[1] || '';

/** Keep genuine points and explicit breaks. Sampling never synthesizes values. */
function boundedRows(rows, maxRows) {
  if (rows.length <= maxRows) return { rows, sampling: 'none' };
  const required = new Set([0, rows.length - 1]);
  rows.forEach((row, index) => {
    if (row.value === null && (index === 0 || rows[index - 1].value !== null)) {
      required.add(index);
      if (index) required.add(index - 1);
    }
    if (row.value !== null && index && rows[index - 1].value === null) required.add(index);
  });
  // An extremely fragmented series uses a contiguous tail rather than joining across gaps.
  if (required.size >= maxRows) return { rows: rows.slice(-maxRows), sampling: 'tail' };
  const available = maxRows - required.size;
  for (let index = 1; index <= available; index++) required.add(Math.floor(index * (rows.length - 1) / (available + 1)));
  return { rows: [...required].sort((a, b) => a - b).map(index => rows[index]), sampling: 'stride' };
}

function temporal(record, rawRows, { field, scale = 1, unit = '', label, title, kind = 'series', bounds, valid = finite,
  summary = [] }, maxRows) {
  const payload = record.payload;
  const rows = rawRows.flatMap(row => {
    const time = timeOf(row);
    if (time === null) return [];
    const raw = typeof field === 'function' ? field(row) : row?.[field];
    return [{ time, value: valid(raw) ? raw * scale : null }];
  }).sort((a, b) => a.time - b.time);
  const numeric = rows.filter(row => finite(row.value));
  if (numeric.length < 2) return null;
  const bounded = boundedRows(rows, maxRows), latest = numeric.at(-1);
  return {
    kind, title, unit, series: [{ id: typeof field === 'string' ? field : 'value', label, rows: bounded.rows }],
    ...(bounds ? { bounds } : {}), summary: summary.length ? summary : [{ id: 'latest', label: 'Latest', value: latest.value, unit, time: latest.time }],
    notes: notes(payload), evidence_id: record.id, source: payload.source || payload.venue || record.tool,
    observed_at: finite(payload.observed_at) ? payload.observed_at : record.created_at,
    coverage: { input_rows: rawRows.length, valid_rows: numeric.length, shown_rows: bounded.rows.length,
      excluded_invalid: rawRows.length - rows.length, explicit_gaps: rows.length - numeric.length,
      sampled: bounded.sampling !== 'none', sampling: bounded.sampling, excluded_by_limit: rows.length - bounded.rows.length,
      from: bounded.rows[0].time, to: bounded.rows.at(-1).time },
  };
}

/** A bounded, independently drawable projection; metadata-only results have no visual. */
function chartVisual(record, { title, outcome, maxRows = 1000 } = {}) {
  const payload = record?.payload;
  if (!payload || typeof payload !== 'object' || !Number.isInteger(maxRows) || maxRows < 4) return null;
  if (payload.kind === 'perp_funding' && Array.isArray(payload.history)) {
    const hours = payload.venue === 'hyperliquid' ? 1 : finite(payload.interval_hours) && payload.interval_hours > 0 ? payload.interval_hours : null;
    const interval = hours ? `${hours}h` : 'provider interval (duration unavailable)';
    const summary = [];
    if (finite(payload.current?.rate)) summary.push({ id: 'current', label: 'Current funding', value: payload.current.rate * 100, unit: '%', suffix: `per ${interval}`, time: payload.current.time });
    if (finite(payload.mean_annualized)) summary.push({ id: 'mean_annualized', label: 'Annualized mean', value: payload.mean_annualized * 100, unit: '%', suffix: 'per year · no compounding' });
    return temporal(record, payload.history, { field: 'rate', scale: 100, unit: '%', label: `Funding per ${interval}`,
      title: `${payload.symbol || 'Perpetual'} · funding per ${interval}`, kind: 'funding', summary }, maxRows);
  }
  const predictionHistory = ['polymarket_history', 'kalshi_history'].includes(payload.kind)
    || ['get_polymarket_price_history', 'get_kalshi_history'].includes(record.tool);
  if (predictionHistory && Array.isArray(payload.rows)) {
    return temporal(record, payload.rows, { field: 'price', scale: 100, unit: '¢', kind: 'prediction', bounds: [0, 100],
      valid: value => finite(value) && value >= 0 && value <= 1,
      title: title || payload.title || 'Outcome price history', label: outcome || payload.outcome || payload.outcome_label || 'Outcome price' }, maxRows);
  }
  const rows = Array.isArray(payload.rows) ? payload.rows : null;
  if (!rows?.length) return null;
  if (rows.some(row => timeOf(row) !== null)) {
    const field = ['close', 'value', 'price', 'tvl_usd'].find(name => rows.some(row => finite(row?.[name])));
    if (!field) return null;
    const unit = field === 'tvl_usd' ? 'USD' : currency(payload);
    const label = field === 'tvl_usd' ? 'TVL' : field === 'close' || field === 'price' ? 'Price' : text(payload.measure) || 'Value';
    return temporal(record, rows, { field, unit, label, title: payload.title || `${payload.symbol || payload.coin || payload.asset || payload.name || label} · history` }, maxRows);
  }
  // Explicit labelled values with a shared declared unit are comparable. Other tables stay tables.
  if (!text(payload.unit) || !rows.every(row => row && typeof row.label === 'string' && (row.value === null || finite(row.value)))) return null;
  const values = rows.filter(row => finite(row.value));
  if (values.length < 2) return null;
  return { kind: 'comparison', title: payload.title || 'Recorded comparison', unit: payload.unit,
    categories: values.slice(0, 50).map((row, index) => ({ id: String(index), label: row.label, value: row.value })),
    summary: [], notes: notes(payload), evidence_id: record.id, source: payload.source || payload.venue || record.tool,
    observed_at: finite(payload.observed_at) ? payload.observed_at : record.created_at,
    coverage: { input_rows: rows.length, valid_rows: values.length, shown_rows: Math.min(50, values.length),
      excluded_invalid: rows.length - values.length, sampled: false, sampling: 'none', excluded_by_limit: Math.max(0, values.length - 50) } };
}

/** UI-only full retained records and typed views; the model keeps its separate digest. */
export function composerVisual(record, options = {}) {
  if (!record || !Object.hasOwn(record, 'payload')) return null;
  const { maxRows = 1000 } = options;
  if (!Number.isInteger(maxRows) || maxRows < 4) return null;
  const records = projectRecords(record.payload, { title: options.title || 'Research result' });
  const domain = domainProjection(record, { temporal, maxRows });
  const chart = chartVisual(record, options);
  const views = domain.views.length ? domain.views : chart ? [{ ...chart, id: 'history' }] : [];
  const primary = views[0];
  const payload = record.payload || {};
  return { ...records, ...(primary || {}), title: primary?.title || records.title,
    tables: annotateTables(records.tables, domain.annotations), fields: records.fields.map(field => {
      const spec = domain.fieldAnnotations[field.id];
      return spec ? { ...field, unit: spec.unit, value: finite(field.value) ? field.value * spec.scale : field.value } : field;
    }),
    summary: domain.summary.length ? domain.summary : primary?.summary || [],
    ...(views.length ? { views } : {}), ...(domain.timeline ? { timeline: domain.timeline } : {}),
    notes: notes(payload), evidence_id: record.id, source: payload.source || payload.venue || record.tool,
    observed_at: finite(payload.observed_at) ? payload.observed_at : record.created_at,
    coverage: { ...records.coverage, ...(primary?.coverage || {}), mode: primary?.series ? 'time_series' : primary?.categories ? 'comparison' : domain.timeline ? 'timeline' : records.coverage.mode },
  };
}
