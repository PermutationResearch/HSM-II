// Output shaping (2026-11-08): what the model reads of a tool result. Truncation is the tool's job, not the model's:
// a result over the budget reaches the model as a digest (every scalar, each array's count with its first and last
// items, nested objects one level down) plus an evidence handle, and zoom() reads any part of the stored result by
// path, in pages, so the model never re-fetches to see what it was given or invents plumbing to cut output down.
export const SHAPE_BUDGET = 6000;
const STRING_CAP = 400;

const scalar = v => v === null || ['string', 'number', 'boolean'].includes(typeof v);
const cut = v => (typeof v === 'string' && v.length > STRING_CAP ? `${v.slice(0, STRING_CAP)}… (${v.length} chars)` : v);

/** A bounded view of any JSON value: depth-limited, arrays as {count, first, last}. */
export function digest(value, depth = 0) {
  if (scalar(value)) return cut(value);
  if (Array.isArray(value)) {
    if (value.length <= 3 && depth < 2 && JSON.stringify(value).length < 600) return value.map(v => digest(v, depth + 1));
    return { count: value.length, first: value.slice(0, 2).map(v => digest(v, depth + 1)), last: value.length > 2 ? digest(value.at(-1), depth + 1) : undefined };
  }
  if (typeof value === 'object') {
    if (depth >= 3) return { keys: Object.keys(value).slice(0, 12), size: JSON.stringify(value).length };
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, digest(v, depth + 1)]));
  }
  return String(value);
}

/** What the model gets for an over-budget result: the digest, the handle and how to read more. */
export function shapeForModel(payload, { tool, evidenceId, budget = SHAPE_BUDGET } = {}) {
  if (!Number.isInteger(budget) || budget < 512) throw new Error('Output budget must be at least 512 bytes');
  const bytes = v => Buffer.byteLength(JSON.stringify(v), 'utf8');
  let view = digest(payload);
  if (bytes(view) > budget - 400) {
    const top = Object.entries(payload && typeof payload === 'object' ? payload : {});
    view = { ...Object.fromEntries(top.filter(([, v]) => scalar(v)).map(([k, v]) => [k, cut(v)])), other_fields: top.filter(([, v]) => !scalar(v)).map(([k, v]) => `${k} (${Array.isArray(v) ? `${v.length} items` : 'object'})`) };
  }
  const result = { tool, evidence_id: evidenceId, model_context_truncated: true,
    full_size: bytes(payload ?? null), retrieval: 'Use zoom_evidence with the evidence_id and path to retrieve retained data.' };
  // Keep declared page provenance ahead of row digests, without digesting away its field values.
  if (payload?.provenance?.schema === 'evidence-page-provenance/v1') {
    result.provenance = payload.provenance;
    if (bytes(result) > budget - 128) result.provenance = { parent_evidence_id: payload.provenance.parent_evidence_id,
      metadata_omitted: true, retrieval_path: 'provenance' };
  }
  let omitted = 0;
  for (const [key, value] of Object.entries(view)) {
    if (Object.hasOwn(result, key)) continue;
    result[key] = value;
    if (bytes(result) > budget - 64 && key === 'other_fields' && Array.isArray(value)) {
      result[key] = [];
      for (const item of value) { result[key].push(item); if (bytes(result) > budget - 64) { result[key].pop(); omitted++; } }
    } else if (bytes(result) > budget - 64) { delete result[key]; omitted++; }
  }
  if (omitted) result.omitted_fields = omitted;
  if (bytes(result) > budget) throw new Error('Output budget is too small for the evidence envelope');
  return result;
}

/** Resolve a dotted path (rows.3.price, events.0.markets) inside a value. */
export function atPath(value, path = '') {
  let here = value;
  for (const part of String(path).split('.').filter(Boolean)) {
    if (here === null || typeof here !== 'object') throw new Error(`nothing at ${path}: ${part} is past a ${here === null ? 'null' : typeof here}`);
    const key = Array.isArray(here) && /^-?\d+$/.test(part) ? (Number(part) < 0 ? here.length + Number(part) : Number(part)) : part;
    if (!(key in here)) throw new Error(`nothing at ${path}: no ${part}${Array.isArray(here) ? ` (${here.length} items)` : ` (fields: ${Object.keys(here).slice(0, 15).join(', ')})`}`);
    here = here[key];
  }
  return here;
}

/** Declarations from the retained parent and selected ancestors, never guessed from prices or save time. */
export function evidenceProvenance({id = null, payload}, path = '') {
  const prior = payload?.kind === 'evidence_zoom' && payload.provenance?.schema === 'evidence-page-provenance/v1' ? payload.provenance : null;
  const contexts = prior?.contexts ? structuredClone(prior.contexts) : [];
  const add = (value, at, root = false) => {
    const fields = keys => {
      const entries = keys.filter(k => value && !Array.isArray(value) && Object.hasOwn(value, k)).map(k => {
        const v = value[k] ?? null, retrieval_path = [at, k].filter(Boolean).join('.');
        return [k, JSON.stringify(v).length <= 1200 ? structuredClone(v) : {omitted: true, retrieval_path}];
      });
      return entries.length ? Object.fromEntries(entries) : null;
    };
    const entry = {path: at,
      source: fields(['source', 'source_id', 'source_url', 'provider', 'venue', 'exchange', 'series_id']),
      timestamps: fields(['observed_at', 'observed_at_ms', 'provider_time', 'provider_timestamp', 'source_as_of', 'site_as_of', 'as_of', 'fetched_at', 'quote_time', 'quote_at', 'timestamp', 'time', 'block_timestamp']),
      units: fields(['units', 'unit', 'metric_units', 'currency', 'quote_currency', 'base_currency', 'settlement_currency', 'interval_hours', 'interval_basis', 'rate_type']),
      scope: fields(['symbol', 'underlying', 'expiry', 'interval']),
      note: fields(['note'])?.note ?? null};
    if (root || Object.values(entry).slice(1).some(v => v !== null)) contexts.push(entry);
  };
  const parts = String(path).split('.').filter(Boolean);
  for (let i = 0; i <= parts.length; i++) {
    const at = parts.slice(0, i).join('.'); let value;
    try { value = atPath(payload, at); } catch { break; } // Card-derived paths still inherit the raw parent.
    if (!prior) add(value, at, i === 0);
    for (const key of ['meta', 'metadata']) if (value?.[key] && !Array.isArray(value[key])) add(value[key], [at, key].filter(Boolean).join('.'));
  }
  return {schema: 'evidence-page-provenance/v1', parent_evidence_id: id,
    origin_evidence_id: prior?.origin_evidence_id ?? id, contexts};
}

/** One page of a stored result at a path: arrays by item, strings by character, objects whole when they fit. */
export function zoom(value, { path = '', offset = 0, limit = 20, budget = 12000 } = {}) {
  const here = atPath(value, path), start = Math.max(0, Number(offset) || 0), n = Math.min(Math.max(Number(limit) || 20, 1), 200);
  if (Array.isArray(here)) {
    const items = [];
    let used = 0, i = start;
    for (; i < Math.min(here.length, start + n); i += 1) { const size = JSON.stringify(here[i]).length; if (items.length && used + size > budget) break; items.push(here[i]); used += size; }
    return { path, type: 'array', count: here.length, offset: start, items, next_offset: i < here.length ? i : null };
  }
  if (typeof here === 'string') return { path, type: 'string', length: here.length, offset: start, text: here.slice(start, start + budget), next_offset: start + budget < here.length ? start + budget : null };
  if (here && typeof here === 'object') {
    const text = JSON.stringify(here);
    return text.length <= budget ? { path, type: 'object', value: here } : { path, type: 'object', value: digest(here), note: 'Too large to show whole: zoom into one of its fields.' };
  }
  return { path, type: typeof here, value: here };
}

// Engine-drawn rows (numbers, pairs, timed rows) are digested even under budget; named rows stay whole.
const point = r => typeof r === 'number' || Array.isArray(r) || Object.keys(r || {}).some(k => /^(time|t|ts|date)$/.test(k));
export const seriesHeavy = (value, depth = 0) => {
  if (depth > 2 || value === null || typeof value !== 'object') return false;
  return Object.values(value).some(item => Array.isArray(item) ? item.length > 20 && point(item[0]) : seriesHeavy(item, depth + 1));
};
