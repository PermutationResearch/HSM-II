// Immutable, content-addressed record of one source observation.
// The id is the SHA-256 of the canonical body, so a changed field changes the id.
import { createHash } from 'node:crypto';

export const SNAPSHOT_SCHEMA = 'research-evidence-snapshot/v1';

export function canonicalJson(value) {
  if (value === null || typeof value === 'string' || typeof value === 'boolean') return JSON.stringify(value);
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) throw new TypeError('Evidence cannot hold a non-finite number');
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(',')}]`;
  if (typeof value === 'object') {
    const keys = Object.keys(value).sort();
    return `{${keys.map(key => `${JSON.stringify(key)}:${canonicalJson(value[key])}`).join(',')}}`;
  }
  throw new TypeError(`Evidence cannot hold a ${typeof value}`);
}

export const sha256 = text => createHash('sha256').update(text).digest('hex');

function deepFreeze(value) {
  if (value && typeof value === 'object') {
    Object.values(value).forEach(deepFreeze);
    Object.freeze(value);
  }
  return value;
}

// `fields` hold what the calculation reads. `card` holds what the existing visual shows.
// A failed source is still evidence: it keeps its errors and has null fields.
export function createSnapshot({ source_id, source_url, request, observed_at_ms, provider_time = null, units, fields = null, card = null, coverage, errors = [], raw_sha256 = null, raw_bytes = null, truncated = false }) {
  if (typeof source_id !== 'string' || !source_id) throw new TypeError('Snapshot needs a source_id');
  if (typeof source_url !== 'string' || !/^https:\/\//.test(source_url)) throw new TypeError('Snapshot needs an https source_url');
  if (!Number.isSafeInteger(observed_at_ms) || observed_at_ms <= 0) throw new TypeError('Snapshot needs observed_at_ms');
  if (!units || typeof units !== 'object') throw new TypeError('Snapshot needs units');
  if (!coverage || typeof coverage !== 'object') throw new TypeError('Snapshot needs coverage');
  if (!Array.isArray(errors)) throw new TypeError('Snapshot errors must be an array');
  if (fields === null && !errors.length) throw new TypeError('A snapshot with no fields must say why');
  const body = { schema: SNAPSHOT_SCHEMA, source_id, source_url, request: request ?? null, observed_at_ms, provider_time, units, fields, card, coverage, errors, raw_sha256, raw_bytes, truncated };
  return deepFreeze({ id: sha256(canonicalJson(body)), ...structuredClone(body) });
}

export function snapshotIntact(snapshot) {
  const { id, ...body } = snapshot;
  return id === sha256(canonicalJson(body));
}
