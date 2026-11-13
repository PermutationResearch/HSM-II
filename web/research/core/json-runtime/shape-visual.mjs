// Shape visuals (owner, 2026-11-10): the json-render example for a set of rows is chosen from the rows' own shape,
// never from a kind the model picks. The rows are read as columns: open/high/low/close over time are candles, a time
// or ordered index with a measure is a series, explicit x/y pairs are a relationship, labelled rows with a measure are
// a comparison, many bare values are a distribution, and anything else is a table. The same contract draws any
// product's rows; only the rows and column names change. One module serves both sides: visualize_data builds a visual
// from an evidence handle on the server, and the client (through research-registry, window.researchShape) draws a
// result that has no card of its own. Pure: no DOM, no Node built-ins.
const TIME = /^(time|timestamp|ts|t|at|date|observed_at|decision_at|created_at|end_date|expiry|period|settlement_time|cutoff)$/i;
// Another *_ts, *_time, *_at or *_date column is a stamp: neither a measure nor the axis (2026-11-12: last_ts was offered
// as a measure chip; drawing rows along it would turn a market list into a line).
const STAMP = /(^|_)(time|timestamp|ts|at|date)$/i;
const INDEX = /^(days|day|step|horizon|horizon_days|horizon_hours|tenor|strike|threshold|window|lag|fold)$/i;
const ID = /(^|_)(id|rank|chain_id|address|ticker|token_id|market_id|cusip)$/i;
// A column that never changes (2026-11-13: NVDA's dividends drew a flat "0.01 amount" line) is not a measure: with
// nothing else to chart, the rows show as a table.
// A yes/no column stored as 0/1 (is_stock, has_rules) is a flag, never a measure (2026-11-12: a Trenches market card
// drew "is_stock" as its chart). The default measure is the most telling one: a price, value or volume by name, else
// the column with the most distinct values.
const FLAG = /^(is|has|can|was)_/i, PRIMARY = /(^|_)(price|close|last|value|mark|usd|volume|market_cap|mcap|tvl|change|return|rate|pct|apr|apy)(_|$)/i;
const MAX_ROWS = 1000, MAX_COLUMNS = 12, MAX_COMPARED = 60, MIN_DISTRIBUTION = 20, BINS = 12;

/** Unix seconds from a number (seconds or milliseconds) or an ISO date string; NaN otherwise. */
export function seconds(v) {
  if (typeof v === 'number' && Number.isFinite(v)) return v > 1e11 ? v / 1000 : v;
  if (typeof v === 'string' && /^\d{4}-\d{2}-\d{2}/.test(v)) { const t = Date.parse(v); return Number.isFinite(t) ? t / 1000 : NaN; }
  return NaN;
}
const stamp = s => new Date(s * 1000).toISOString().slice(0, 16).replace('T', ' ').replace(/ 00:00$/, '');
const isRecords = v => Array.isArray(v) && v.length >= 2 && v.slice(0, 5).every(r => r && typeof r === 'object' && !Array.isArray(r));

/** The largest array of records in a payload (to depth 3), with its dotted path. */
export function shapeRecords(payload) {
  let best = null;
  const visit = (v, path, depth) => {
    if (depth > 3 || !v || typeof v !== 'object') return;
    if (Array.isArray(v)) { if (isRecords(v) && (!best || v.length > best.rows.length)) best = { path, rows: v }; return; }
    for (const [k, x] of Object.entries(v)) visit(x, path ? `${path}.${k}` : k, depth + 1);
  };
  visit(payload, '', 0);
  return best;
}

/** The records at a dotted path (rows, result.rows, events.0.markets), or null when there are none. */
export function recordsAt(payload, path) {
  let v = payload;
  for (const part of String(path).split('.').filter(Boolean)) v = v == null ? undefined : v[/^\d+$/.test(part) && Array.isArray(v) ? Number(part) : part];
  return isRecords(v) ? v : null;
}

/** Columns with their role: time, index, measure, id, label, other or empty. Nested numeric objects are flattened one level (values.TxCnt). */
export function shapeColumns(rows) {
  const sample = rows.slice(0, 60), paths = new Map();
  for (const r of sample) for (const [k, v] of Object.entries(r)) {
    if (v && typeof v === 'object' && !Array.isArray(v)) { for (const [k2, v2] of Object.entries(v)) if (v2 == null || typeof v2 === 'number') paths.set(`${k}.${k2}`, [k, k2]); }
    else if (!Array.isArray(v)) paths.set(k, [k]);
  }
  return [...paths].map(([key, p]) => {
    const get = r => (p.length === 1 ? r?.[p[0]] : r?.[p[0]]?.[p[1]]), values = sample.map(get).filter(v => v != null && v !== ''), name = p.at(-1);
    if (!values.length) return { key, get, role: 'empty' };
    if (TIME.test(name) && values.every(v => Number.isFinite(seconds(v)))) return { key, get, role: 'time' };
    if (values.every(v => typeof v === 'number' && Number.isFinite(v))) return { key, get, role: ID.test(name) ? 'id' : STAMP.test(name) ? 'other' : INDEX.test(name) ? 'index' : FLAG.test(name) || values.every(v => v === 0 || v === 1) ? 'flag' : new Set(values).size < 2 ? 'constant' : 'measure', distinct: new Set(values).size };
    return { key, get, role: values.every(v => typeof v === 'string') ? 'label' : 'other' };
  });
}

/**
 * The shape the rows already have and its visual. measure picks the drawn column (default: the first measure);
 * '__table' asks for the table. Returns { shape, columns, measures, measure, visual } where visual is
 * { kind, rows } or { kind: 'data_grid', grid }, ready for the json-render VisualCard.
 */
export function shapeOf(rows, { measure, columns } = {}) {
  let cols = shapeColumns(rows);
  if (Array.isArray(columns) && columns.length) { const keep = new Set(columns); cols = cols.filter(c => keep.has(c.key) || ['time', 'index', 'label'].includes(c.role)); }
  const by = role => cols.filter(c => c.role === role), measures = by('measure').sort((a, b) => (PRIMARY.test(b.key) - PRIMARY.test(a.key)) || (b.distinct - a.distinct)), time = by('time')[0], index = by('index')[0], labels = by('label');
  const shown = cols.filter(c => c.role !== 'empty').slice(0, MAX_COLUMNS), describe = { columns: shown.map(c => ({ key: c.key, role: c.role })), measures: measures.map(c => c.key) };
  const table = () => ({ shape: 'table', ...describe, measure: null, visual: { kind: 'data_grid', grid: { columns: shown.map(c => ({ key: c.key, label: c.key.replaceAll('_', ' ') })), records: rows.slice(0, MAX_ROWS).map(r => Object.fromEntries(shown.map(c => [c.key, c.get(r) ?? null]))) } } });
  const pick = measures.find(c => c.key === measure) || measures[0];
  if (measure === '__table' || !pick) return table();
  const order = time || index, at = r => (time ? seconds(time.get(r)) : order.get(r));
  const sorted = order ? [...rows].sort((a, b) => at(a) - at(b)) : rows, name = (r, i) => labels.slice(0, 2).map(c => c.get(r)).filter(Boolean).join(' · ') || String(i + 1);
  const ohlc = ['open', 'high', 'low', 'close'].map(k => measures.find(c => c.key === k));
  if (time && ohlc.every(Boolean) && (measure == null || measure === 'candles'))
    return { shape: 'candles', ...describe, measure: 'candles', visual: { kind: 'candlestick', rows: sorted.slice(-MAX_ROWS).map(r => ({ label: stamp(at(r)), at: at(r), open: ohlc[0].get(r), high: ohlc[1].get(r), low: ohlc[2].get(r), close: ohlc[3].get(r) })).filter(r => [r.open, r.high, r.low, r.close].every(Number.isFinite)) } };
  if (order) return { shape: 'series', ...describe, measure: pick.key, visual: { kind: 'time_series', rows: sorted.slice(-MAX_ROWS).map(r => ({ label: time ? stamp(at(r)) : `${order.key} ${order.get(r)}`, ...(time ? { at: at(r) } : {}), value: pick.get(r) })).filter(r => Number.isFinite(r.value)) } };
  const x = measures.find(c => c.key === 'x'), y = measures.find(c => c.key === 'y');
  if (x && y && (measure == null || measure === 'x/y')) return { shape: 'relationship', ...describe, measure: 'x/y', visual: { kind: 'scatter', rows: rows.slice(0, MAX_ROWS).map((r, i) => ({ label: name(r, i).slice(0, 140), x: x.get(r), y: y.get(r) })).filter(r => Number.isFinite(r.x) && Number.isFinite(r.y)) } };
  if (labels.length && rows.length <= MAX_COMPARED) return { shape: 'comparison', ...describe, measure: pick.key, visual: { kind: 'bar', rows: rows.map((r, i) => ({ label: name(r, i).slice(0, 140), value: pick.get(r) })).filter(r => Number.isFinite(r.value)) } };
  const values = rows.map(pick.get).filter(Number.isFinite);
  if (values.length >= MIN_DISTRIBUTION) {
    const lo = Math.min(...values), hi = Math.max(...values), w = (hi - lo) / BINS || 1, edge = v => String(Number(v.toPrecision(3)));
    const bins = Array.from({ length: BINS }, (_, i) => ({ label: `${edge(lo + i * w)}–${edge(lo + (i + 1) * w)}`, value: 0 }));
    for (const v of values) bins[Math.min(BINS - 1, Math.floor((v - lo) / w))].value++;
    return { shape: 'distribution', ...describe, measure: pick.key, visual: { kind: 'histogram', rows: bins } };
  }
  return table();
}

/** What a result says it is missing: source errors, a partial list, more rows, excluded or pending outcomes. */
export function shapeGaps(payload, found) {
  const d = payload && typeof payload === 'object' ? payload : {}, gaps = [], count = v => (Array.isArray(v) ? v.length : v && typeof v === 'object' ? Object.keys(v).length : 0);
  if (count(d.errors)) gaps.push(`${count(d.errors)} source error${count(d.errors) === 1 ? '' : 's'}`);
  if (count(d.partial)) gaps.push(`partial: ${count(d.partial)} left out`);
  if (d.has_more === true || d.more === true) gaps.push('more rows exist than shown');
  const why = (d.coverage || d.check?.coverage)?.exclusion_reasons;
  if (why) for (const [k, v] of Object.entries(why)) if (Number(v) > 0) gaps.push(`${v} ${k.replaceAll('_', ' ')}`);
  if (found && Number.isFinite(d.total) && d.total > found.rows.length) gaps.push(`${found.rows.length} of ${d.total} shown`);
  return gaps;
}

/**
 * A json-render visual for an evidence handle: the rows at path (or the largest record list), drawn in the shape they
 * have. title and summary are the model's words; everything plotted comes from the stored result.
 */
export function evidenceVisual({ evidence_id, tool, payload, path, measure, columns, title, summary, suggestions }) {
  const found = path ? { path, rows: recordsAt(payload, path) } : shapeRecords(payload);
  if (!found?.rows) throw new Error(path ? `No list of records at ${path} in ${evidence_id}; omit path to use the largest one` : `${evidence_id} holds no list of records to draw`);
  const s = shapeOf(found.rows, { measure, columns });
  if (measure && measure !== '__table' && s.measure !== measure && !['candles', 'x/y'].includes(measure)) throw new Error(`${measure} is not a numeric column at ${found.path}; columns: ${s.measures.join(', ') || 'none'}`);
  const observed = seconds(payload?.observed_at ?? payload?.as_of ?? payload?.evaluated_at);
  const gaps = shapeGaps(payload, found);
  return {
    ...s.visual,
    title: String(title || `${tool} · ${s.measure && !['candles', 'x/y'].includes(s.measure) ? s.measure : found.path}`).slice(0, 120),
    source: `${payload?.source || tool} · ${found.rows.length} rows at ${found.path} · evidence ${evidence_id}`.slice(0, 500),
    ...(summary ? { summary: String(summary).slice(0, 600) } : {}),
    ...(Array.isArray(suggestions) && suggestions.length ? { suggestions: suggestions.slice(0, 3) } : {}),
    ...(Number.isFinite(observed) ? { observed_at: `${stamp(observed)} UTC` } : {}),
    unit: s.measure && !['candles', 'x/y'].includes(s.measure) ? s.measure.slice(0, 40) : '',
    ...(gaps.length ? { assumptions: gaps.join(' · ').slice(0, 500) } : {}),
    shape: s.shape, measures: s.measures, evidence_id, path: found.path,
  };
}
