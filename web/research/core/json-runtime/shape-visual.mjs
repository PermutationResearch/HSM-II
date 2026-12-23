// Shape visuals (owner, 2026-11-10): the json-render example for a set of rows is chosen from the rows' own shape,
// never from a kind the model picks. The rows are read as columns: open/high/low/close over time are candles, a time
// or ordered index with a measure is a series, explicit x/y pairs are a relationship, labelled rows with a measure are
// a comparison, many bare values are a distribution, and anything else is a table. The same contract draws any
// product's rows; only the rows and column names change. One module serves both sides: visualize_data builds a visual
// from an evidence handle on the server, and the client (through research-registry, window.researchShape) draws a
// result that has no card of its own. Pure: no DOM, no Node built-ins.
import { axisFor } from './axis-scale.mjs';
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
// Bars for amounts per interval (owner, 2026-11-22: liquidations drawn as a line read like a price). A sum per bar such as
// liquidations, volume or flow is drawn as bars; a level (a price, open interest, a balance) stays a line. A long/short
// or buy/sell pair over time is drawn as paired bars on one chart.
const FLOW = /liquidat|volume|notional|inflow|outflow|net_?flow|(^|_)(long|short|buy|sell)_(usd|notional|qty|size|count)$|(^|_)(count|trades)$/i;
const LEVEL = /price|close|open_interest|balance|tvl|supply|cap|rate|pct|yield|ratio/i;
const flowLike = key => FLOW.test(key) && !LEVEL.test(key);
// Funding is paid per interval and swings around zero, so it reads as bars too (owner, 2026-11-22), rate or not.
const barLike = key => flowLike(key) || /funding/i.test(key);
const pairOf = measures => { for (const c of measures) { const m = /^(long|buy)_(.+)$/.exec(c.key), other = m && measures.find(d => d.key === `${m[1] === 'long' ? 'short' : 'sell'}_${m[2]}`); if (other && flowLike(c.key)) return [c.key, other.key]; } return null; };

/** Unix seconds from a number (seconds or milliseconds) or an ISO date string; NaN otherwise. */
export function seconds(v) {
  if (typeof v === 'number' && Number.isFinite(v)) return v > 1e11 ? v / 1000 : v;
  if (typeof v === 'string' && /^\d{4}-\d{2}-\d{2}/.test(v)) { const t = Date.parse(v); return Number.isFinite(t) ? t / 1000 : NaN; }
  return NaN;
}
export const displayUnit = unit => /(?:^|_)(?:pct|percent)$/i.test(String(unit || '')) ? '%' : String(unit || '');
const stamp = s => new Date(s * 1000).toISOString().slice(0, 16).replace('T', ' ').replace(/ 00:00$/, '');
const isRecords = v => Array.isArray(v) && v.length >= 2 && v.slice(0, 5).every(r => r && typeof r === 'object' && !Array.isArray(r));
// A single line cannot represent multiple securities, even if their timestamps do not overlap.
const mixedSecurities = rows => ['symbol', 'ticker', 'instrument', 'instrument_id', 'security_id'].some(key => new Set(rows.map(r => r?.[key]).filter(v => v != null && v !== '')).size > 1);
const mixedVenues = rows => ['venue', 'exchange', 'market_id', 'pair'].some(key => new Set(rows.map(r => r?.[key]).filter(v => typeof v === 'string' && v)).size > 1);
const distinctAxis = (rows, col, isTime) => { const values=rows.map(row=>isTime?seconds(col.get(row)):col.get(row)); return values.every(Number.isFinite) && new Set(values).size === values.length; };

// A scatter names its axes after the columns drawn, with the unit their names and values say (2026-11-21).
const scatterAxes = (x, y, points, rows) => ({ x_axis: axisFor(x.key, points.map(p => p.x), rows), y_axis: axisFor(y.key, points.map(p => p.y), rows) });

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
    if (/^expiry$/i.test(name) && values.every(v => Number.isFinite(seconds(v)))) return { key, get, role: 'expiry' };
    // A creation timestamp on distinct tokens describes each token, not a shared price history.
    if (/^created_at$/i.test(name) && sample.length > 1 && ['mint','symbol'].some(id => sample.every(r => typeof r[id] === 'string' && r[id]) && new Set(sample.map(r => r[id])).size === sample.length)) return { key, get, role: 'other' };
    if (TIME.test(name) && values.every(v => Number.isFinite(seconds(v)))) return { key, get, role: 'time' };
    if (values.every(v => typeof v === 'number' && Number.isFinite(v))) return { key, get, role: ID.test(name) ? 'id' : STAMP.test(name) ? 'other' : INDEX.test(name) ? 'index' : FLAG.test(name) || values.every(v => v === 0 || v === 1) ? 'flag' : new Set(values).size < 2 ? 'constant' : 'measure', distinct: new Set(values).size };
    return { key, get, role: values.every(v => typeof v === 'string') ? 'label' : 'other' };
  });
}

// Match a complete column name in the question only when one recorded measure wins.
export function suggestMeasure(rows, question) {
  const normalize = value => String(value || '').replace(/([a-z])([A-Z])/g,'$1 $2').toLowerCase().replace(/[^a-z0-9]+/g,' ').replace(/\b(?:pct|percent|usd|usdc)\b/g,' ').replace(/\b([a-z]{4,})s\b/g,'$1').replace(/\s+/g,' ').trim();
  const text=` ${normalize(question)} `;
  const matches=shapeColumns(rows).filter(c=>c.role==='measure').map(c=>({key:c.key,phrase:normalize(c.key)})).filter(c=>c.phrase.length>=3 && text.includes(` ${c.phrase} `)).map(c=>({...c,score:c.phrase.split(' ').length}));
  const max=Math.max(0,...matches.map(c=>c.score)),best=matches.filter(c=>c.score===max);
  return best.length===1?best[0].key:null;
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
  // Explicit group/label cells form a two-dimensional grid; missing pairs remain empty rather than becoming zero.
  const group=cols.find(c=>c.key==='group'&&c.role==='label'),label=cols.find(c=>c.key==='label'&&c.role==='label');
  const cell=pick||cols.find(c=>['measure','constant','flag'].includes(c.role));
  if ((measure == null || measure === cell?.key) && !by('time').length && !by('index').length && group && label && cell && rows.length<=100 && rows.every(r=>typeof group.get(r)==='string'&&typeof label.get(r)==='string'&&Number.isFinite(cell.get(r)))) {
    const groups=new Set(rows.map(group.get)),labels=new Set(rows.map(label.get)),pairs=new Set(rows.map(r=>JSON.stringify([group.get(r),label.get(r)])));
    if(groups.size>=2&&labels.size>=2&&pairs.size===rows.length) return {shape:'heatmap',...describe,measures:describe.measures.length?describe.measures:[cell.key],measure:cell.key,visual:{kind:'heatmap',rows:rows.map(r=>({group:group.get(r),label:label.get(r),value:cell.get(r)}))}};
  }
  if (measure === '__table' || !pick || ((time || index) && mixedSecurities(rows))) return table();
  const expiry = by('expiry')[0];
  if (expiry && !time && rows.length <= MAX_COMPARED) return { shape: 'comparison', ...describe, measure: pick.key, visual: { kind: 'bar', rows: [...rows].sort((a,b) => seconds(expiry.get(a))-seconds(expiry.get(b))).map(r => ({label: String(expiry.get(r)).slice(0, 10), value: pick.get(r)})).filter(r => Number.isFinite(r.value)) } };
  const order = time || index, at = r => (time ? seconds(time.get(r)) : order.get(r));
  if (order && (mixedVenues(rows) || !distinctAxis(rows,order,Boolean(time)))) return table();
  const sorted = order ? [...rows].sort((a, b) => at(a) - at(b)) : rows, name = (r, i) => labels.slice(0, 2).map(c => c.get(r)).filter(Boolean).join(' · ') || String(i + 1);
  const ohlc = ['open', 'high', 'low', 'close'].map(k => measures.find(c => c.key === k));
  if (time && ohlc.every(Boolean) && (measure == null || measure === 'candles') && rows.some(r=>ohlc.some(c=>!Number.isFinite(c.get(r))))) return table();
  if (time && ohlc.every(Boolean) && (measure == null || measure === 'candles'))
    return { shape: 'candles', ...describe, measure: 'candles', visual: { kind: 'candlestick', rows: sorted.slice(-MAX_ROWS).map(r => ({ label: stamp(at(r)), at: at(r), open: ohlc[0].get(r), high: ohlc[1].get(r), low: ohlc[2].get(r), close: ohlc[3].get(r) })).filter(r => [r.open, r.high, r.low, r.close].every(Number.isFinite)) } };
  const pair = time && (measure == null || measure === '__pair') && pairOf(measures), paired = pair && pairedTimeSeries(rows, pair[0], pair[1]);
  if (paired) return { shape: 'paired', ...describe, measure: '__pair', visual: { ...paired, style: 'bars', rows: paired.rows.slice(-MAX_ROWS) } };
  if (order && rows.some(r=>!Number.isFinite(pick.get(r)))) return table();
  if (order) return { shape: 'series', ...describe, measure: pick.key, visual: { kind: 'time_series', ...(time && barLike(pick.key) ? { style: 'bars' } : {}), rows: sorted.slice(-MAX_ROWS).map(r => ({ label: time ? stamp(at(r)) : `${order.key} ${order.get(r)}`, ...(time ? { at: at(r) } : {}), value: pick.get(r) })).filter(r => Number.isFinite(r.value)) } };
  const x = measures.find(c => c.key === 'x'), y = measures.find(c => c.key === 'y');
  if (x && y && (measure == null || measure === 'x/y')) { const points = rows.slice(0, MAX_ROWS).map((r, i) => ({ label: name(r, i).slice(0, 140), x: x.get(r), y: y.get(r) })).filter(r => Number.isFinite(r.x) && Number.isFinite(r.y)); return { shape: 'relationship', ...describe, measure: 'x/y', visual: { kind: 'scatter', ...scatterAxes(x, y, points, rows), rows: points } }; }
  if (labels.length && rows.length <= MAX_COMPARED) return { shape: 'comparison', ...describe, measure: pick.key, visual: { kind: 'bar', rows: rows.map((r, i) => ({ label: name(r, i).slice(0, 140), value: pick.get(r) })).filter(r => Number.isFinite(r.value)) } };
  const values = rows.map(pick.get).filter(Number.isFinite);
  if (values.length >= MIN_DISTRIBUTION) {
    const lo = Math.min(...values), hi = Math.max(...values), w = (hi - lo) / BINS || 1, edge = v => String(Number(v.toPrecision(3)));
    const suffix=displayUnit(pick.key)==='%'?'%':'';
    const bins = Array.from({ length: BINS }, (_, i) => ({ label: `${edge(lo + i * w)}–${edge(lo + (i + 1) * w)}${suffix}`, value: 0 }));
    for (const v of values) bins[Math.min(BINS - 1, Math.floor((v - lo) / w))].value++;
    return { shape: 'distribution', ...describe, measure: pick.key, visual: { kind: 'histogram', unit: 'observations', rows: bins } };
  }
  return table();
}

/** What a result says it is missing: source errors, a partial list, more rows, excluded or pending outcomes. */
export function shapeGaps(payload, found) {
  const d = payload && typeof payload === 'object' ? payload : {}, gaps = [], count = v => (Array.isArray(v) ? v.length : v && typeof v === 'object' ? Object.keys(v).length : 0);
  if (count(d.errors)) gaps.push(`${count(d.errors)} source error${count(d.errors) === 1 ? '' : 's'}`);
  if (count(d.partial)) gaps.push(`partial: ${count(d.partial)} left out`);
  if (d.has_more === true || d.more === true) gaps.push('more rows exist than shown');
  const missing=Number.isFinite(d.missing_requested_intervals)?d.missing_requested_intervals:Array.isArray(d.missing_intervals)?d.missing_intervals.reduce((n,x)=>n+(Number.isFinite(x?.count)?x.count:0),0):0;
  if (missing>0) gaps.push(`${missing} requested interval${missing===1?'':'s'} missing`);
  const why = (d.coverage || d.check?.coverage)?.exclusion_reasons;
  if (why) for (const [k, v] of Object.entries(why)) if (Number(v) > 0) gaps.push(`${v} ${k.replaceAll('_', ' ')}`);
  if (found && Number.isFinite(d.total) && d.total > found.rows.length) gaps.push(`${found.rows.length} of ${d.total} shown`);
  return gaps;
}

/** Two explicitly identified, complete measures over the same recorded times. */
export function pairedTimeSeries(rows, first, second) {
  const cols=shapeColumns(rows), time=cols.find(c=>c.role==='time'), a=cols.find(c=>c.key===first), b=cols.find(c=>c.key===second);
  if(!time||!a||!b||mixedSecurities(rows)||a.key===b.key||rows.length<2||rows.some(r=>!Number.isFinite(seconds(time.get(r)))||!Number.isFinite(a.get(r))||!Number.isFinite(b.get(r))))return null;
  const points=rows.map(r=>({at:seconds(time.get(r)),label:stamp(seconds(time.get(r))),value:a.get(r),after:b.get(r)})).sort((x,y)=>x.at-y.at);
  if(points.some((r,i)=>i>0&&r.at===points[i-1].at))return null;
  return {kind:'time_series',series_names:[first.replaceAll('_',' '),second.replaceAll('_',' ')],rows:points};
}

// Explicit visual requests still read every field from the retained rows. Reject incompatible shapes instead of
// silently drawing a misleading chart; callers can fall back to the shape-selected view.
function requestedVisual(rows, kind, measure, columns) {
  const limit = ['time_series','area','stacked_area','candlestick','table','data_grid','histogram'].includes(kind) ? 1000 : 100;
  if (rows.length > limit) throw new Error(`Cannot draw ${kind}: ${rows.length} rows exceed the ${limit} row limit; select a suitable evidence path`);
  if (['time_series', 'area', 'candlestick'].includes(kind) && mixedSecurities(rows)) throw new Error(`Cannot draw ${kind}: multiple securities require separate series; use a table or filter to one security`);
  if (['time_series','area','candlestick'].includes(kind) && mixedVenues(rows)) throw new Error(`Cannot draw ${kind}: multiple venues or markets require separate series`);
  const cols = shapeColumns(rows), find = name => cols.find(c => c.key === name), chosen = Array.isArray(columns) ? columns.map(find).filter(Boolean) : [];
  const numeric = cols.filter(c => ['measure','index','constant','flag'].includes(c.role));
  const byName = (...names) => names.map(find).find(Boolean);
  const label = chosen.find(c => c.role === 'label') || byName('label','name','symbol','category','target','destination') || cols.find(c => c.role === 'label');
  const group = chosen.filter(c => c.role === 'label')[1] || byName('group','source','from','category');
  const val = find(measure) || chosen.find(c => numeric.includes(c)) || numeric.find(c => c.role === 'measure');
  const x = find('x') || chosen.filter(c => numeric.includes(c))[0], y = find('y') || chosen.filter(c => numeric.includes(c))[1], z = find('z') || chosen.filter(c => numeric.includes(c))[2];
  const fail = () => { throw new Error(`Cannot draw ${kind}: evidence lacks the required compatible columns or values`); };
  const n = (c,r) => c && Number.isFinite(c.get(r)) ? c.get(r) : undefined;
  const name = (r,i) => String(label?.get(r) ?? i+1).slice(0,140);
  const valueKinds = ['bar','treemap','donut','radar','waffle','waterfall','heatmap','sankey','time_series','area','stacked_area'];
  if (valueKinds.includes(kind)) {
    if (!val || (['heatmap','sankey','stacked_area'].includes(kind) && (!group || !label || group.key === label.key))) fail();
    let data = rows.map((r,i) => ({label:name(r,i),value:n(val,r),...(group ? {group:String(group.get(r) ?? '').slice(0,100)} : {})}));
    if (data.some(r => r.value === undefined)) throw new Error(`Cannot draw ${kind}: complete numeric values are required`);
    if ( (['treemap','donut','radar','waffle','sankey','stacked_area'].includes(kind) && (data.some(r=>r.value<0) || !data.some(r=>r.value>0)))) fail();
    const time=cols.find(c=>c.role==='time'), index=cols.find(c=>c.role==='index'), order=time||index;
    if(kind==='time_series'&&chosen.filter(c=>numeric.includes(c)).length===2){const pair=chosen.filter(c=>numeric.includes(c));const visual=pairedTimeSeries(rows,pair[0].key,pair[1].key);if(!visual)fail();return visual}
    if (['time_series','area','stacked_area'].includes(kind)) { if (!order) fail(); if(kind!=='stacked_area'&&!distinctAxis(rows,order,Boolean(time))) throw new Error(`Cannot draw ${kind}: distinct axis values are required`); data=rows.map((r,i)=>({...data[i],label:time?stamp(seconds(time.get(r))):String(index.get(r)),_order:time?seconds(time.get(r)):index.get(r),...(time?{at:seconds(time.get(r))}:{})})).sort((a,b)=>a._order-b._order).map(({_order,...r})=>r); }
    return {kind,rows:data.slice(0, ['time_series','area','stacked_area'].includes(kind)?1000:100)};
  }
  if (kind === 'table') { const before=byName('before'),after=byName('after'); if(!before||!after) return shapeOf(rows,{measure:'__table',columns}).visual; return {kind,rows:rows.slice(0,1000).map((r,i)=>({label:name(r,i),before:n(before,r),after:n(after,r)}))}; }
  if (['scatter','scatter_3d','surface_3d'].includes(kind)) {if(!x||!y||(kind!=='scatter'&&!z)) fail(); const points=rows.slice(0,100).map((r,i)=>({label:name(r,i),x:n(x,r),y:n(y,r),...(kind!=='scatter'?{z:n(z,r)}:{})})); return {kind,...(kind==='scatter'?scatterAxes(x,y,points,rows):{}),rows:points};}
  if (kind === 'data_grid') return shapeOf(rows,{measure:'__table',columns}).visual;
  if (kind === 'histogram') {if(!val) fail(); const vals=rows.map(r=>n(val,r)); if(vals.some(v=>v===undefined)||vals.length<2) fail(); const lo=Math.min(...vals),hi=Math.max(...vals),w=(hi-lo)/BINS||1, bins=Array.from({length:BINS},(_,i)=>({label:`${Number((lo+i*w).toPrecision(3))}–${Number((lo+(i+1)*w).toPrecision(3))}${displayUnit(val.key)==='%'?'%':''}`,value:0})); for(const v of vals) bins[Math.min(BINS-1,Math.floor((v-lo)/w))].value++; return {kind,rows:bins}; }
  if (kind === 'candlestick') {const shaped=shapeOf(rows,{measure:'candles',columns}); if(shaped.visual.kind!=='candlestick') fail();return shaped.visual;}
  throw new Error(`Unsupported visual type: ${kind}`);
}

/**
 * A json-render visual for an evidence handle: the rows at path (or the largest record list), drawn in the shape they
 * have. title and summary are the model's words; everything plotted comes from the stored result.
 */
export function evidenceVisual({ evidence_id, tool, payload, path, measure, columns, title, summary, suggestions, kind }) {
  if (kind === 'cost_simulator') {
    const inputs = payload?.inputs;
    if (!inputs || typeof inputs !== 'object') throw new Error('Cost simulator requires recorded inputs');
    return {kind, inputs, title: String(title || 'Cost simulator').slice(0,120), source: `${payload?.source || tool} · evidence ${evidence_id}`.slice(0,500), unit: String(payload?.unit || '').slice(0,40), evidence_id};
  }
  const found = path ? { path, rows: recordsAt(payload, path) } : shapeRecords(payload);
  if (!found?.rows) throw new Error(path ? `No list of records at ${path} in ${evidence_id}; omit path to use the largest one` : `${evidence_id} holds no list of records to draw`);
  const s = shapeOf(found.rows, { measure, columns });
  const replayComparison=payload?.kind==='toraniko_replay'&&payload.symbol&&!measure&&(!columns||columns.length===0)&&(!kind||kind==='time_series');
  const replayPair=replayComparison?pairedTimeSeries(found.rows,'return_pct','fitted_return_pct'):null;
  if(replayComparison&&!replayPair)throw new Error('Cannot compare actual and fitted returns: complete values at distinct recorded dates are required');
  if(replayPair)replayPair.series_names=['Actual','Model fit'];
  if (measure && measure !== '__table' && s.measure !== measure && !(s.shape === 'table' && s.measures.includes(measure)) && !['candles', 'x/y'].includes(measure)) throw new Error(`${measure} is not a numeric column at ${found.path}; columns: ${s.measures.join(', ') || 'none'}`);
  const observed = seconds(payload?.observed_at ?? payload?.as_of ?? payload?.evaluated_at);
  const gaps = shapeGaps(payload, found);
  const drawn = replayPair || (kind ? requestedVisual(found.rows, kind, measure, columns) : s.visual);
  // A time series the model asked for gets bars by the same rule as one chosen by shape: every drawn column an amount per interval.
  const keys = drawn.series_names ? drawn.series_names.map(n => n.replaceAll(' ', '_')) : columns?.length ? columns : [measure || s.measure];
  if (drawn.kind === 'time_series' && !drawn.style && !replayPair && keys.length && keys.every(k => k && barLike(k))) drawn.style = 'bars';
  return {
    ...drawn,
    title: String(title || `${tool} · ${s.measure && !['candles', 'x/y', '__pair'].includes(s.measure) ? s.measure : found.path}`).slice(0, 120),
    source: `${payload?.source || tool} · ${found.rows.length} rows at ${found.path} · evidence ${evidence_id}`.slice(0, 500),
    ...(summary ? { summary: String(summary).slice(0, 600) } : {}),
    ...(Array.isArray(suggestions) && suggestions.length ? { suggestions: suggestions.slice(0, 3) } : {}),
    ...(Number.isFinite(observed) ? { observed_at: `${stamp(observed)} UTC` } : {}),
    unit: (kind === 'histogram' || (!kind && s.visual.kind === 'histogram')) ? 'observations' : s.measure && !['candles', 'x/y', '__pair'].includes(s.measure) ? displayUnit(s.measure.slice(0, 40)) : '',
    ...(gaps.length ? { assumptions: gaps.join(' · ').slice(0, 500) } : {}),
    shape: s.shape, measures: s.measures, evidence_id, path: found.path,
  };
}
