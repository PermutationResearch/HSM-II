// Watch reports (2026-11-11): one card that lays out a set of things to watch the way a desk note does — a headline
// scorecard, a strip of reference tiles, then one row per item with its price, change, a few facts and an intraday line
// marked at its high, its low and an optional threshold. The model decides what deserves a place and how it is grouped;
// this module and its renderer decide how it looks. Every number is read from a stored tool result by reference
// ({evidence_id, path}); text fields carry no figures, so nothing in the card is typed by the model.
import { atPath } from '../output-shape.mjs';
import { hasNumericClaim } from '../numeric-grounding.mjs';

const HANDLE = { type: 'string', pattern: '^ev_[0-9a-f]{16}$' };
// pct: the value is in percent; ratio: a fraction shown as percent (a hit rate of 0.8 reads 80%).
const FORMATS = ['usd', 'pct', 'ratio', 'number', 'bps', 'price'];
// A reference is one string, evidence id, colon, path, and an optional |format: "ev_0123456789abcdef:rows.3.close|usd".
const REF = { type: 'string', pattern: `^ev_[0-9a-f]{16}:[^|]{1,200}(\\|(${FORMATS.join('|')}))?$` };
const parseRef = ref => { if (ref == null) return null; const m = /^(ev_[0-9a-f]{16}):([^|]{1,200})(?:\|([a-z]+))?$/.exec(String(ref)); if (!m || (m[3] && !FORMATS.includes(m[3]))) throw new Error(`"${String(ref).slice(0, 60)}" is not a reference like ev_0123456789abcdef:rows.3.close|usd`); return { evidence_id: m[1], path: m[2], format: m[3] }; };
const TEXT = max => ({ type: 'string', minLength: 1, maxLength: max });
const SERIES = { type: 'object', properties: { evidence_id: HANDLE, path: { type: 'string', maxLength: 200 }, x: { type: 'string', maxLength: 60 }, y: { type: 'string', maxLength: 60 }, relative: { type: 'boolean' } }, required: ['evidence_id'], additionalProperties: false };
const ROW = { type: 'object', properties: { label: TEXT(40), sublabel: TEXT(80), status: { type: 'string', enum: ['hit', 'miss', 'up', 'down', 'watch'] }, value: REF, change: REF,
  facts: { type: 'array', maxItems: 4, items: { type: 'object', properties: { label: TEXT(40), value: REF, text: TEXT(80) }, required: ['label'], additionalProperties: false } },
  series: SERIES, threshold: { type: 'object', properties: { value: REF, label: TEXT(40) }, required: ['value'], additionalProperties: false } }, required: ['label'], additionalProperties: false };
const TIME_KEYS = ['time', 't', 'ts', 'timestamp', 'date', 'at', 'open_time'], VALUE_KEYS = ['close', 'value', 'price', 'mark', 'rate', 'y', 'c'];

export const WATCH_SCHEMA = { type: 'object', properties: {
  title: TEXT(120), subtitle: TEXT(200),
  score: { type: 'object', properties: { value: REF, label: TEXT(40), detail: TEXT(80) }, required: ['value', 'label'], additionalProperties: false },
  facts: { type: 'array', maxItems: 3, items: { type: 'object', properties: { label: TEXT(40), value: REF, text: TEXT(120) }, required: ['label'], additionalProperties: false } },
  notes: { type: 'array', maxItems: 3, items: { type: 'object', properties: { label: TEXT(40), text: TEXT(300) }, required: ['label', 'text'], additionalProperties: false } },
  tiles: { type: 'array', maxItems: 6, items: { type: 'object', properties: { label: TEXT(40), value: REF, change: REF }, required: ['label', 'value'], additionalProperties: false } },
  rows: { type: 'array', minItems: 1, maxItems: 12, items: ROW }, footnote: TEXT(400) }, required: ['title', 'rows'], additionalProperties: false };

/** A tool result's number at a path, with where it came from; throws naming the reference that does not hold one. */
function figure(read, value, where) {
  const ref = parseRef(value);
  if (!ref) return null;
  const at = atPath(read(ref.evidence_id).payload, ref.path), n = typeof at === 'string' && at.trim() !== '' ? Number(at) : at;
  if (typeof n !== 'number' || !Number.isFinite(n)) throw new Error(`${where}: ${ref.evidence_id} ${ref.path} is not a number`);
  return { value: n, format: ref.format ?? null, source: `${read(ref.evidence_id).tool}: ${ref.path}` };
}
const pick = (row, keys, explicit) => (explicit && explicit in row ? explicit : keys.find(k => k in row));
/** A line from a list of rows or [x, y] pairs: up to 160 points, its high and low, in percent of the first when asked. */
function line(read, s, where) {
  const e = read(s.evidence_id), list = atPath(e.payload, s.path || '');
  if (!Array.isArray(list) || list.length < 2) throw new Error(`${where}: ${s.evidence_id} ${s.path || '(root)'} is not a list of points`);
  const pairs = list.map(r => (Array.isArray(r) ? [Number(r[0]), Number(r[1])] : r && typeof r === 'object' ? [Number(r[pick(r, TIME_KEYS, s.x)]), Number(r[pick(r, VALUE_KEYS, s.y)])] : [NaN, NaN])).filter(([x, y]) => Number.isFinite(x) && Number.isFinite(y));
  if (pairs.length < 2) throw new Error(`${where}: no numeric points at ${s.path || '(root)'}; name x and y`);
  const step = Math.max(1, Math.ceil(pairs.length / 160)), points = pairs.filter((_, i) => i % step === 0 || i === pairs.length - 1);
  const base = points[0][1], relative = s.relative === true && base !== 0, shown = relative ? points.map(([x, y]) => [x, (y / base - 1) * 100]) : points;
  const at = f => shown.reduce((best, p, i) => (f(p[1], shown[best][1]) ? i : best), 0), hi = at((a, b) => a > b), lo = at((a, b) => a < b);
  return { points: shown, relative, base, high: { x: shown[hi][0], y: shown[hi][1], raw: points[hi][1] }, low: { x: shown[lo][0], y: shown[lo][1], raw: points[lo][1] }, source: `${e.tool}: ${s.path || '(root)'}` };
}
/** Words only: a figure belongs in a reference, so a text field that states one is refused. */
function words(text, where) {
  if (text == null) return null;
  if (hasNumericClaim(String(text))) throw new Error(`${where}: "${String(text).slice(0, 60)}" states a number; put the number in a reference`);
  return String(text);
}

/** Resolve a watch report against the evidence store; the result is the card the renderer draws. */
export function resolveWatch(args, read) {
  const report = { kind: 'watch_report', title: words(args.title, 'title'), subtitle: words(args.subtitle, 'subtitle'), footnote: words(args.footnote, 'footnote'), observed_at: Math.floor(Date.now() / 1000) };
  if (args.score) report.score = { label: words(args.score.label, 'score.label'), detail: words(args.score.detail, 'score.detail'), ...figure(read, args.score.value, 'score') };
  report.facts = (args.facts || []).map((f, i) => ({ label: words(f.label, `facts[${i}].label`), text: words(f.text, `facts[${i}].text`), figure: figure(read, f.value, `facts[${i}]`) }));
  report.notes = (args.notes || []).map((n, i) => ({ label: words(n.label, `notes[${i}].label`), text: words(n.text, `notes[${i}].text`) }));
  report.tiles = (args.tiles || []).map((t, i) => ({ label: words(t.label, `tiles[${i}].label`), value: figure(read, t.value, `tiles[${i}].value`), change: figure(read, t.change, `tiles[${i}].change`) }));
  report.rows = args.rows.map((r, i) => {
    const series = r.series ? line(read, r.series, `rows[${i}].series`) : null, threshold = r.threshold ? figure(read, r.threshold.value, `rows[${i}].threshold`) : null;
    return { label: words(r.label, `rows[${i}].label`), sublabel: words(r.sublabel, `rows[${i}].sublabel`), status: r.status ?? null, value: figure(read, r.value, `rows[${i}].value`), change: figure(read, r.change, `rows[${i}].change`),
      facts: (r.facts || []).map((f, j) => ({ label: words(f.label, `rows[${i}].facts[${j}].label`), text: words(f.text, `rows[${i}].facts[${j}].text`), figure: figure(read, f.value, `rows[${i}].facts[${j}]`) })),
      series, threshold: threshold && { ...threshold, label: words(r.threshold.label, `rows[${i}].threshold.label`), y: series?.relative ? (threshold.value / series.base - 1) * 100 : threshold.value } };
  });
  return report;
}

export function createWatchTool({ evidence = null } = {}) {
  let store = evidence;
  const open = async () => { if (!store) { const [{ createEvidenceStore }, { researchHome }] = await Promise.all([import('../evidence-store.mjs'), import('../research-home.mjs')]); store = createEvidenceStore({ home: researchHome() }); } return store; };
  return { name: 'present_watch', description: 'Lay out a watch report as one card, like a desk note: a title, an optional headline score (a hit rate, a total) with a few facts and short notes, a strip of reference tiles (indices, majors), then one row per item with its value, change, up to four facts and an intraday line marked at its high and low and an optional threshold. Use it when several items are watched or compared side by side and a reader should decide at a glance. Every number is a reference string "ev_<id>:<path>|<format>" into an earlier tool result in this turn (format: usd, pct for a value in percent, ratio for a fraction, number, bps, price); a series names an evidence_id and the path of a list of rows or [x, y] pairs (relative: true draws percent from the first point). Labels, notes and the footnote are words: a figure in them is refused.',
    inputSchema: WATCH_SCHEMA, annotations: { readOnlyHint: true },
    handler: async args => { const s = await open(); return resolveWatch(args, id => s.get(id)); } };
}
