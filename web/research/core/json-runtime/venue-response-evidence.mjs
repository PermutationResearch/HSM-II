// Preserve exact, bounded provider responses for a multi-read Polymarket snapshot.
import { gzipSync, gunzipSync } from 'node:zlib';
import { canonicalJson, sha256 } from '../evidence-snapshot.mjs';

const LIMIT = 2_000_000;
const list = value => {
  if (Array.isArray(value)) return value;
  try { const parsed = JSON.parse(value); return Array.isArray(parsed) ? parsed : []; } catch { return []; }
};

export function packVenueResponses(records) {
  return records.map(record => ({
    url: record.url, status: record.status, observed_at_ms: record.observed_at_ms,
    bytes: record.bytes, sha256: sha256(record.buffer), gzip_base64: gzipSync(record.buffer).toString('base64'),
  }));
}

export function venueResponsesDigest(records) {
  return sha256(canonicalJson(records.map(({ gzip_base64, ...item }) => item)));
}

export function unpackVenueResponses(records) {
  let total = 0;
  return records.map(record => {
    const bytes = gunzipSync(Buffer.from(record.gzip_base64, 'base64'), { maxOutputLength: LIMIT });
    total += bytes.length;
    if (total > LIMIT || bytes.length !== record.bytes || sha256(bytes) !== record.sha256) throw new Error('Polymarket provider response mismatch');
    return { ...record, text: bytes.toString('utf8') };
  });
}

export function venueMarketsFromResponses(records, query) {
  const search = records.find(record => {
    const url = new URL(record.url);
    return url.pathname === '/public-search' && url.searchParams.get('optimized') === 'true' && url.searchParams.get('q') === query && record.status === 200;
  });
  if (!search) throw new Error('Optimized search response missing');
  const data = JSON.parse(search.text), details = new Map();
  for (const record of records) {
    const url = new URL(record.url);
    if (url.pathname !== '/markets' || record.status !== 200) continue;
    const slug = url.searchParams.get('slug');
    let body;
    try { body = JSON.parse(record.text); } catch { continue; }
    const match = Array.isArray(body) ? body.find(market => market.slug === slug) : null;
    if (match) details.set(slug, match);
  }
  return (Array.isArray(data.events) ? data.events : []).filter(event => event.closed === false).slice(0, 3)
    .flatMap(event => (Array.isArray(event.markets) ? event.markets : []).filter(market => market.closed === false).slice(0, 8).map(market => details.get(market.slug) || market))
    .slice(0, 5).map(market => ({
      question: String(market.question ?? 'Market').slice(0, 300),
      outcomes: list(market.outcomes).slice(0, 10).map((label, i) => ({ label: String(label).slice(0, 100), price: list(market.outcomePrices)[i] ?? null })),
    }));
}

export function venueResponseIntegrity(snapshot) {
  const records = snapshot.fields?.provider_responses;
  if (!records) return true;
  try {
    const raw = unpackVenueResponses(records);
    return venueResponsesDigest(records) === snapshot.raw_sha256
      && raw.reduce((total, record) => total + record.bytes, 0) === snapshot.raw_bytes
      && canonicalJson(venueMarketsFromResponses(raw, snapshot.fields.query)) === canonicalJson(snapshot.fields.markets);
  } catch { return false; }
}

// Keeps the exact provider bytes while market-data parses them for its card.
export function recordingFetch(fetchImpl, signal, { maxTotalBytes = Infinity, maxResponseBytes, now = Date.now } = {}) {
  const records = [];
  let total = 0;
  const fetchAndRecord = async (url, options = {}) => {
    const signals = [options.signal, signal].filter(Boolean);
    const response = await fetchImpl(url, signals.length ? { ...options, signal: signals.length === 1 ? signals[0] : AbortSignal.any(signals) } : options);
    const reader = response.body?.getReader();
    const chunks = [];
    let size = 0;
    if (reader) {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        size += value.byteLength;
        if (size > maxResponseBytes || total + size > maxTotalBytes) {
          await reader.cancel();
          throw new Error('Provider response exceeded the size limit');
        }
        chunks.push(value);
      }
    }
    const bytes = Buffer.concat(chunks);
    if (total + bytes.length > maxTotalBytes) throw new Error('Provider response exceeded the size limit');
    total += bytes.length;
    records.push({ url: String(url), request_body: options.body ?? null, status: response.status, observed_at_ms: now(), buffer: bytes, text: bytes.toString('utf8'), bytes: bytes.length });
    return new Response(bytes, { status: response.status, headers: response.headers });
  };
  return { fetch: fetchAndRecord, records };
}
