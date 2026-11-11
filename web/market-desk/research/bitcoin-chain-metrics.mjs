// Bitcoin chain metrics under Alpha Lab's names (2026-11-09): the desk reverse-engineered Alpha Lab's research
// methods, and the owner ruled that the chat never calls Alpha Lab. Its 500 on-chain BTC metric definitions (the dated
// offline snapshot in research-reference/) are rebuilt from Bitview series by sources/bitview: 355 exactly, the rest
// named with the reason they are out of reach. Search finds a metric by name or id and says whether it is available;
// the metric tool returns its daily history with the formula it used.
import { readFileSync } from 'node:fs';
import { alphalabRecipe, UNAVAILABLE } from '../../research/sources/bitview/bitview.mjs';

const REFERENCE = new URL('../research-reference/alphalab-reference-2026-11-06.json', import.meta.url);
let cache;
const catalog = () => (cache ??= JSON.parse(readFileSync(REFERENCE, 'utf8')).calls.metrics_btc.value.filter(m => m.category === 'On-chain'));
const status = id => { const r = alphalabRecipe(id); return !r ? { available: false, reason: 'no recipe' } : r.unavailable ? { available: false, reason: UNAVAILABLE[r.unavailable] } : { available: true, how: r.how, unit: r.unit }; };
const words = s => String(s || '').toLowerCase().replace(/[–—]/g, '-').split(/[^a-z0-9.<>+-]+/).filter(Boolean);

export function searchChainMetrics({ query = '', limit = 20 } = {}) {
  const q = words(query), list = catalog();
  const scored = list.map(m => { const hay = `${m.id} ${m.label} ${m.subcategory || ''}`.toLowerCase(); return { m, score: (m.label.toLowerCase().replace(/[^a-z0-9]+/g, ' ').trim() === q.join(' ') ? 5 : 0) + q.reduce((s, w) => s + (hay.includes(w) ? (m.label.toLowerCase().split(/[^a-z0-9.]+/).includes(w) || m.id === w ? 2 : 1) : 0), 0) }; })
    .filter(x => !q.length || x.score > 0).sort((a, b) => b.score - a.score || a.m.label.localeCompare(b.m.label));
  const rows = scored.slice(0, Math.min(Math.max(1, limit), 60)).map(({ m }) => ({ id: m.id, label: m.label, group: m.subcategory || m.category, ...status(m.id) }));
  const all = list.map(m => status(m.id)), available = all.filter(s => s.available).length;
  return { kind: 'chain_metric_search', source: 'Alpha Lab metric names (offline snapshot, 2026-11-06) rebuilt from Bitview', query, total_matches: scored.length, rows, coverage: { on_chain: list.length, available },
    note: 'Alpha Lab names only; values come from Bitview, never from Alpha Lab or Glassnode. Unavailable metrics say why.' };
}

export function bitcoinChainTools(bitview) {
  const labelOf = id => catalog().find(m => m.id === id);
  async function metric({ metric, days = 365 } = {}) {
    const key = String(metric || '').trim(), byLabel = catalog().find(m => m.label.toLowerCase() === key.toLowerCase() || m.id === key);
    if (!byLabel) { const near = searchChainMetrics({ query: key, limit: 5 }).rows.map(r => `${r.id} (${r.label})`); throw new Error(`No Alpha Lab on-chain metric named "${key}"${near.length ? `; closest: ${near.join(', ')}` : ''}`); }
    const r = await bitview.metric({ id: byLabel.id, days });
    const values = r.rows.map(x => x.value), last = r.rows.at(-1), first = r.rows[0];
    const hi = r.rows.reduce((b, x) => (b === null || x.value > b.value ? x : b), null), lo = r.rows.reduce((b, x) => (b === null || x.value < b.value ? x : b), null);
    return { ...r, label: byLabel.label, group: byLabel.subcategory, latest: last?.value ?? null, latest_date: last?.date ?? null, first_value: first?.value ?? null, first_date: first?.date ?? null,
      period_high: hi?.value ?? null, period_high_date: hi?.date ?? null, period_low: lo?.value ?? null, period_low_date: lo?.date ?? null, days: values.length,
      presentation_hints: { already_displayed: 'chart of this metric with its formula', note: 'The chart is on screen; cite latest, period_high and period_low instead of drawing it again.' } };
  }
  const read = { readOnlyHint: true, openWorldHint: true };
  return [
    { name: 'bitcoin_chain_metric', description: 'Daily history of a Bitcoin on-chain cohort or valuation metric under its Alpha Lab name, rebuilt from Bitview chain data: SOPR and aSOPR, MVRV and MVRV-Z, NUPL, realized cap and realized price, HODL waves, long- and short-term holder supply and SOPR, supply, realized P/L and spent volume by coin age, wallet size or profit band, Puell, NVT, stock-to-flow, reserve risk, dormancy, liveliness. Give the Alpha Lab id or label; every metric named here is valid, so call this directly for it and search only for one not named here. Not for exchange flows or basic activity counts.',
      inputSchema: { type: 'object', additionalProperties: false, required: ['metric'], properties: { metric: { type: 'string', minLength: 2, maxLength: 80, description: 'Alpha Lab metric id (sopr, mvrv_z, hodlw_1y_2y, brk_rcap_age_1y_2y) or its label (STH-SOPR)' }, days: { type: 'integer', minimum: 2, maximum: 7000 } } }, annotations: read, handler: metric },
    { name: 'search_bitcoin_chain_metrics', description: 'Find Bitcoin on-chain metrics by name among Alpha Lab\'s 500 on-chain definitions, with whether each can be rebuilt from Bitview and, if not, why (entity clustering, proprietary formula, band edges, missing series).',
      inputSchema: { type: 'object', additionalProperties: false, properties: { query: { type: 'string', maxLength: 120 }, limit: { type: 'integer', minimum: 1, maximum: 60 } } }, annotations: read, handler: args => searchChainMetrics(args) },
  ];
}
