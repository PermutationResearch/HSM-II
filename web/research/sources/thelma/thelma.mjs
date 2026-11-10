// THELMA public panels (2026-11-08): the owner's own site, thelmafinance.com, public /data views, no login. The model
// targets carry, per stock, an expected return, company, sector and evidence scores and constraints. The pipeline
// that builds them stopped in late September 2026, so every answer states the panel's as-of date and age.
const BASE = 'https://www.thelmafinance.com/data';

export function createThelma({ fetchImpl = fetch, now = () => Date.now(), ttlMs = 30 * 60_000 } = {}) {
  const cache = new Map();
  async function view(name) {
    const hit = cache.get(name);
    if (hit && now() - hit.at < ttlMs) return hit.body;
    const response = await fetchImpl(`${BASE}/${name}.json`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(20000) });
    if (!response.ok) throw new Error(`THELMA ${name} returned HTTP ${response.status}`);
    const body = await response.json();
    cache.set(name, { at: now(), body });
    return body;
  }
  const rowsOf = body => (Array.isArray(body.model_targets?.rows) ? body.model_targets.rows : Array.isArray(body.rows) ? body.rows : []);
  const age = asOf => { const t = Date.parse(`${asOf}T21:00:00Z`); return Number.isFinite(t) ? Math.max(0, Math.round((now() - t) / 86400_000)) : null; };
  /** One stock's model-target row, or the top targets by expected return. */
  async function panel({ symbol, limit = 15 } = {}) {
    const body = await view('model-targets'), rows = rowsOf(body), s = symbol ? String(symbol).trim().toUpperCase() : null;
    const pick = r => ({ rank: r.rank ?? null, symbol: r.symbol || r.ticker, bucket: r.bucket_label || r.bucket || null, verdict: r.verdict ?? null, sizing_verdict: r.sizing_verdict ?? null, expected_return_pct: r.expected_return_pct ?? null, probability_weighted_return_pct: r.probability_weighted_return_pct ?? null,
      company_score: r.company_score ?? null, sector_score: r.sector_score ?? null, evidence_score: r.evidence_score ?? null, model_target_weight: r.model_target_weight ?? null, max_allowed_weight: r.max_allowed_weight ?? null,
      constraints: Array.isArray(r.constraints) ? r.constraints.slice(0, 6).map(c => (typeof c === 'string' ? c : c.label || c.code || c.type)).filter(Boolean) : null });
    const chosen = s ? rows.filter(r => String(r.symbol || r.ticker).toUpperCase() === s).map(pick) : rows.map(pick).filter(r => Number.isFinite(r.expected_return_pct)).sort((a, b) => b.expected_return_pct - a.expected_return_pct).slice(0, Math.min(Math.max(limit, 1), 64));
    if (s && !chosen.length) throw new Error(`THELMA's model targets do not include ${s} (${rows.length} names)`);
    return { kind: 'thelma_panel', source: 'THELMA public model targets (thelmafinance.com)', as_of: body.as_of ?? body.model_targets?.as_of ?? null, age_days: age(body.as_of), observed_at: Math.floor(now() / 1000), symbol: s, universe: rows.length, targets: chosen,
      note: `THELMA's own model output as of ${body.as_of}${age(body.as_of) > 7 ? `, ${age(body.as_of)} days old: its pipeline has not published since` : ''}. Model estimates, not measured returns.` };
  }
  return { panel };
}
