// Ideas (2026-11-08). propose_ideas scans a few live sources for things worth a look (funding spreads between venues,
// funding extremes with size behind them, a lending rate gap, cross-venue prediction gaps, frozen hypotheses firing
// now) and returns candidates with their evidence and the test that would check each; it saves nothing. A saved idea
// is a card in <home>/ideas.sqlite. With a flow screener attached, its recent threshold crossings are candidates too,
// each carrying its trigger's forward record so far (trigger-reputation.mjs). A saved idea that can be tracked from an entry value and checked for decay. market_pulse is
// the live cross-venue snapshot: majors, funding, top prediction markets, and the desk's own alerts and ideas.
import { chmodSync, mkdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { lifecycleStatus, explorationScore, round } from './lifecycle.mjs';
import { gradeMove } from './trigger-reputation.mjs';

// A saved idea is a hypothesis (after SPAR): preconditions, steps, rationale, success and failure patterns, and one
// evidence source (a flow trigger, a frozen hypothesis, or a tracked price) whose attributed outcomes give it a computed
// confidence and status. The book is capped and deduplicated.
export const MAX_OPEN_IDEAS = 40;

// A saved idea is a decision, graded once at its review date (web/research/AGENTS.md, 2026-11-09).
export const SIZE_CLASSES = ['probe', 'small', 'standard', 'large'], MAX_HORIZON_HOURS = 8760;
const KINDS = ['crypto', 'perp', 'equity', 'fx', 'rate'];
export function readDeskState(home) {
  try { const s = JSON.parse(readFileSync(join(home, 'desk-state.json'), 'utf8')); return { entries: (s.entries || []).slice(0, 20).map(({ key, kind, status, text, evidence }) => ({ key, kind, status, text, evidence })), recent: (s.recent || []).map(({ at, trace_id, question }) => ({ at, trace_id, question })) }; } catch { return null; }
}
function decisionOf({ selection, size_class, horizon_hours: h, asset, series_kind = 'crypto', direction, cost_bps = 10 }, at) {
  const sel = String(selection ?? '').trim(), a = String(asset ?? '').trim();
  if (sel.length < 3 || sel.length > 200 || !SIZE_CLASSES.includes(size_class) || !(h >= 0.25 && h <= MAX_HORIZON_HOURS)) throw new Error('a saved idea is a decision: selection, size_class and horizon_hours');
  if (a && (!KINDS.includes(series_kind) || !['up', 'down'].includes(direction))) throw new Error('to be priced, give asset, series_kind and direction');
  if (!(cost_bps >= 0 && cost_bps <= 1000)) throw new Error('cost_bps is 0 to 1000');
  return { selection: sel, size_class, horizon_hours: h, review_at: at + Math.round(h * 3600), cost_bps, ...(a && { asset: a, series_kind, direction }) };
}
const normTitle = t => String(t ?? '').toLowerCase().replace(/[^a-z0-9]+/g, ' ').trim();

const pct = v => (Number.isFinite(v) ? `${(v * 100).toFixed(1)}%` : 'n/a');

export function createIdeaDesk({ home, scanners, price, priceAt = async () => null, research, summaries = () => ({}), reputation = () => null, deskState = () => readDeskState(home), now = () => Date.now() }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'ideas.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS ideas (id TEXT PRIMARY KEY, title TEXT NOT NULL, thesis TEXT NOT NULL, invalidation TEXT, evidence TEXT, test TEXT, tags TEXT, hypothesis_id TEXT,
    status TEXT NOT NULL, created_at INTEGER NOT NULL, tracking TEXT, outcome TEXT, closed_at INTEGER)`);
  for (const col of ['shape TEXT', 'trig TEXT', 'decision TEXT', 'desk_state TEXT', 'grade TEXT']) { try { db.exec(`ALTER TABLE ideas ADD COLUMN ${col}`); } catch { /* already there */ } }
  const sec = () => Math.floor(now() / 1000);
  const parse = r => r && { ...r, evidence: JSON.parse(r.evidence || '[]'), test: r.test ? JSON.parse(r.test) : null, tags: JSON.parse(r.tags || '[]'), tracking: r.tracking ? JSON.parse(r.tracking) : null, shape: r.shape ? JSON.parse(r.shape) : null, trigger: r.trig ?? null,
    decision: r.decision ? JSON.parse(r.decision) : null, desk_state: r.desk_state ? JSON.parse(r.desk_state) : null, grade: r.grade ? JSON.parse(r.grade) : null };
  const recordOf = rep => (rep && Number.isFinite(rep.graded) ? lifecycleStatus({ hits: rep.hit ?? 0, n: rep.graded, base: rep.base_rate }) : null);

  async function proposeIdeas({ focus = 'all', limit = 6 } = {}) {
    const want = f => focus === 'all' || focus === f, ideas = [], errors = [];
    const attempt = async (name, work) => { try { await work(); } catch (e) { errors.push({ scanner: name, error: String(e.message || e).slice(0, 160) }); } };
    if (want('perps')) await attempt('funding', async () => {
      const [predicted, ctx] = await Promise.all([scanners.predictedFundings(), scanners.contexts()]);
      const oi = new Map(ctx.map(c => [c.coin, c.open_interest_usd]));
      const spreads = predicted.map(p => { const hl = p.venues.find(v => v.venue === 'Hyperliquid'), others = p.venues.filter(v => v.venue !== 'Hyperliquid'); const far = others.sort((a, b) => Math.abs(b.annualized - (hl?.annualized ?? 0)) - Math.abs(a.annualized - (hl?.annualized ?? 0)))[0]; return hl && far ? { coin: p.coin, hl, other: far, spread: hl.annualized - far.annualized, oi: oi.get(p.coin) ?? 0 } : null; })
        .filter(x => x && x.oi >= 5e6).sort((a, b) => Math.abs(b.spread) - Math.abs(a.spread));
      for (const s of spreads.slice(0, 2)) ideas.push({ title: `${s.coin} funding: Hyperliquid ${pct(s.hl.annualized)} vs ${s.other.venue} ${pct(s.other.annualized)} a year`, kind: 'funding_spread', venue: 'perps',
        thesis: `${s.coin} longs pay ${s.spread > 0 ? 'more on Hyperliquid' : `more on ${s.other.venue}`}; a delta-neutral pair (short where funding is higher, long where lower) would collect about ${pct(Math.abs(s.spread))} a year if the gap held.`,
        evidence: [{ tool: 'get_funding', figure: 'predicted annualized', hyperliquid: round(s.hl.annualized), [s.other.venue.toLowerCase()]: round(s.other.annualized) }, { tool: 'get_open_interest', figure: 'open interest USD', value: Math.round(s.oi) }],
        test: { tool: 'get_funding', args: { venue: 'hyperliquid', symbol: s.coin, days: 30 } }, invalidation: 'The gap closes within days, or fees, basis moves and margin on two venues eat it; predicted rates are the next payment only.' });
      const extremes = ctx.filter(c => c.open_interest_usd >= 2e7 && Number.isFinite(c.funding_hourly)).sort((a, b) => Math.abs(b.funding_hourly) - Math.abs(a.funding_hourly));
      for (const c of extremes.slice(0, 1)) ideas.push({ title: `${c.coin} funding at ${pct(c.funding_hourly * 8760)} a year with ${(c.open_interest_usd / 1e6).toFixed(0)}M open`, kind: 'funding_extreme', venue: 'perps',
        thesis: `Crowded ${c.funding_hourly > 0 ? 'longs' : 'shorts'} on ${c.coin}: funding this far from zero with size behind it has preceded squeezes; worth checking how past extremes resolved.`,
        evidence: [{ tool: 'get_open_interest', figure: 'funding hourly', value: c.funding_hourly, open_interest_usd: Math.round(c.open_interest_usd) }],
        test: { tool: 'get_funding', args: { venue: 'hyperliquid', symbol: c.coin, days: 90 } }, invalidation: 'Funding has sat this high for weeks before without a move.' });
    });
    if (want('flow') && scanners.flowCrossings) await attempt('flow', async () => {
      // Two slots: exploit (the trigger whose record is surest above its base rate) and explore (the least-tested
      // trigger by exploration score), so new triggers get looked at instead of the book freezing on early winners.
      const scored = (await scanners.flowCrossings({ hours: 2 })).map(c => { const rep = reputation(c.trigger); return { c, rep, life: recordOf(rep) }; }).filter(x => x.life?.status !== 'deprecated');
      const totalN = scored.reduce((a, x) => a + (x.rep?.graded ?? 0), 0), byMagnitude = (a, b) => Math.abs(b.c.value) - Math.abs(a.c.value);
      const exploit = scored.filter(x => x.life && x.life.n >= 10).sort((a, b) => b.life.lower - a.life.lower || byMagnitude(a, b))[0];
      const explore = scored.filter(x => x !== exploit).map(x => ({ ...x, score: explorationScore({ hits: x.rep?.hit ?? 0, n: x.rep?.graded ?? 0, totalN }) })).sort((a, b) => b.score - a.score || byMagnitude(a, b));
      // With no tested trigger yet, both slots explore.
      const picks = [...(exploit ? [['exploit', exploit]] : []), ...explore.map(x => ['explore', x])].slice(0, 2);
      for (const [slot, pick] of picks) {
        const { c, rep, life } = pick;
        const record = life?.n ? `So far this trigger hit ${life.hits} of ${life.n} strategy-attributed times: confidence ${pct(life.mean)} (80% ${pct(life.lower)}–${pct(life.upper)}) against a ${pct(life.base)} base rate, status ${life.status}.` : 'This trigger has no attributed record yet, so nothing says it predicts anything.';
        ideas.push({ title: `${c.symbol} ${c.label} on ${c.interval} bars`, kind: 'flow_crossing', venue: 'flow', slot, confidence: life,
          thesis: `The always-on flow screener saw ${c.symbol} cross its ${c.label} threshold (${c.metric} ${round(c.value, 2)}) on the bar closing ${new Date((c.bar_time + c.interval_seconds) * 1000).toISOString().slice(11, 16)} UTC, pointing ${c.direction > 0 ? 'up' : 'down'}. ${record}`,
          evidence: [{ tool: 'flow_screen', figure: c.metric, value: round(c.value, 4), trigger: c.trigger, price: c.price }, ...(rep ? [{ tool: 'trigger_reputation', figure: 'hit rate', value: rep.hit_rate, base_rate: rep.base_rate, graded: rep.graded }] : [])],
          test: { tool: 'flow_state', args: { symbol: c.symbol, interval: c.interval } }, invalidation: `Flow surges are noisy; the trigger's own record is the evidence. The move fails to clear ${c.cost_bps} bps within ${c.horizon_minutes} minutes.` });
      }
    });
    if (want('lending')) await attempt('lending', async () => {
      const r = await scanners.lending();
      const aave = r.rows.find(x => x.protocol === 'Aave v3' && x.usable), best = r.best_supply;
      if (best && aave && best.supply_apy - aave.supply_apy > 0.01) ideas.push({ title: `${r.asset} supply ${pct(best.supply_apy)} on ${best.protocol} ${best.chain} vs ${pct(aave.supply_apy)} on Aave`, kind: 'lending_gap', venue: 'lending',
        thesis: `A ${pct(best.supply_apy - aave.supply_apy)} gap for the same asset; the higher rate pays for something (collateral quality, liquidity, utilization risk).`,
        evidence: [{ tool: 'compare_lending', figure: 'supply APY', best: round(best.supply_apy), aave: round(aave.supply_apy), market: best.market, collateral: best.collateral }],
        test: { tool: 'get_morpho_market_history', args: { market_id: best.market, chain: best.chain, days: 90 } }, invalidation: 'The rate is a utilization spike that mean-reverts within days, or the collateral is thin.' });
    });
    if (want('prediction')) await attempt('divergence', async () => {
      const r = await scanners.divergence();
      for (const p of r.pairs.slice(0, 3)) { const o = p.outcomes.find(x => Number.isFinite(x.gap_pp) && Math.abs(x.gap_pp) >= 3); if (!o) continue;
        ideas.push({ title: `${o.kalshi_outcome || p.kalshi_title}: Kalshi ${Math.round(o.kalshi_price * 100)}¢ vs Polymarket ${Math.round(o.polymarket_price * 100)}¢`, kind: 'venue_gap', venue: 'prediction',
          thesis: `A ${Math.abs(o.gap_pp)}-point gap on what looks like the same question; it is only an opportunity if the two rules resolve the same way.`,
          evidence: [{ tool: 'divergence_scan', figure: 'gap pp', value: o.gap_pp, kalshi_ticker: o.kalshi_ticker, polymarket_token_id: o.polymarket_token_id }],
          test: { tool: 'compare_prediction_venues', args: { kalshi_ticker: o.kalshi_ticker, polymarket_token_id: o.polymarket_token_id } }, invalidation: 'The rules differ (dates, sources, edge cases), or the books are too thin to fill.' }); }
    });
    if (want('series')) await attempt('hypotheses', async () => {
      for (const h of (research.list().hypotheses || []).slice(0, 10)) {
        const g = await research.grade({ id: h.id }).catch(() => null);
        if (g && g.status === 'supported') ideas.push({ title: `Frozen hypothesis holding: ${h.statement}`, kind: 'hypothesis', venue: 'series', thesis: `Out of sample since its freeze the rule hit ${pct(g.out_of_sample.hit_rate)} against a ${pct(g.out_of_sample.base_rate)} base rate.`,
          evidence: [{ tool: 'grade_hypothesis', figure: 'out-of-sample hit rate', value: g.out_of_sample.hit_rate, base_rate: g.out_of_sample.base_rate, fires: g.out_of_sample.fires }], test: { tool: 'grade_hypothesis', args: { id: h.id } }, hypothesis_id: h.id, invalidation: 'The next fires fail; overlapping outcomes overstate the confidence.' });
      }
    });
    return { kind: 'idea_candidates', focus, observed_at: sec(), ideas: ideas.slice(0, Math.min(Math.max(limit, 1), 10)), errors,
      note: 'Candidates for a look, not recommendations: each comes with the figures that raised it, the test that would check it, and what would make it wrong. Nothing is saved until idea_card.' };
  }

  const lines = (v, max = 6) => (Array.isArray(v) ? v.map(x => String(x).trim().slice(0, 300)).filter(Boolean).slice(0, max) : []);
  async function ideaCard({ title, thesis, invalidation, evidence = [], test = null, tags = [], hypothesis_id = null, trigger = null, preconditions = [], steps = [], rationale = '', success_patterns = [], failure_patterns = [], selection, size_class, horizon_hours, asset, series_kind, direction, cost_bps } = {}) {
    const t = String(title ?? '').trim(), th = String(thesis ?? '').trim();
    if (!t || t.length > 160) throw new Error('title must be 1–160 characters');
    if (th.length < 10 || th.length > 1200) throw new Error('thesis must be 10–1200 characters');
    const ev = Array.isArray(evidence) ? evidence.slice(0, 8) : [], trig = trigger ?? ev.find(e => typeof e?.trigger === 'string')?.trigger ?? null;
    if (!ev.length && !trig && !hypothesis_id) throw new Error('no provenance, no entry: attach the evidence the idea rests on (a result, a trigger or a frozen hypothesis)');
    const open = db.prepare("SELECT * FROM ideas WHERE status='open'").all().map(parse);
    const dup = open.find(i => normTitle(i.title) === normTitle(t) || (trig && i.trigger === trig) || (hypothesis_id && i.hypothesis_id === hypothesis_id));
    if (dup) return { kind: 'idea', duplicate_of: dup.id, idea: dup, note: 'Already on the book (same title, trigger or hypothesis); nothing saved. Add to it instead of a second card.' };
    const created = sec(), decision = decisionOf({ selection, size_class, horizon_hours, asset, series_kind, direction, cost_bps }, created);
    if (open.length >= MAX_OPEN_IDEAS) throw new Error(`the book holds ${MAX_OPEN_IDEAS} open ideas, its cap; close one first (list_ideas shows each one's status)`);
    let tracking = null;
    if (decision.asset) {
      const entry = await price({ asset: decision.asset, series_kind: decision.series_kind });
      if (!Number.isFinite(entry)) throw new Error(`no price for ${decision.asset}`);
      tracking = { asset: decision.asset, series_kind: decision.series_kind, direction: decision.direction, entry, entry_at: created };
    }
    const snapshot = { taken_at: created, ...(deskState() ?? { entries: [], recent: [] }) };
    const shape = { preconditions: lines(preconditions), steps: lines(steps), rationale: String(rationale ?? '').slice(0, 600), success_patterns: lines(success_patterns), failure_patterns: lines(failure_patterns) };
    const id = randomUUID();
    db.prepare("INSERT INTO ideas (id, title, thesis, invalidation, evidence, test, tags, hypothesis_id, status, created_at, shape, trig, decision, tracking, desk_state) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'open', ?, ?, ?, ?, ?, ?)")
      .run(id, t, th, invalidation ? String(invalidation).slice(0, 600) : null, JSON.stringify(ev), test ? JSON.stringify(test) : null, JSON.stringify((tags || []).slice(0, 8).map(String)), hypothesis_id, created, JSON.stringify(shape), trig, JSON.stringify(decision), tracking ? JSON.stringify(tracking) : null, JSON.stringify(snapshot));
    return { kind: 'idea', idea: parse(db.prepare('SELECT * FROM ideas WHERE id=?').get(id)), note: `Saved as a decision, graded at review_at${tracking ? '' : ' by hand (no asset)'}.` };
  }

  // Kept once made. A live price counts only within a quarter of the horizon after review_at; later is missed.
  async function gradeOf(idea) {
    const d = idea.decision;
    if (!d || idea.grade) return idea.grade;
    const t = sec(), tr = idea.tracking, store = g => { db.prepare('UPDATE ideas SET grade=? WHERE id=?').run(JSON.stringify(g), idea.id); return g; };
    if (t < d.review_at) return { status: 'pending' };
    if (!tr || tr.entry_at >= d.review_at) return store({ status: 'ungradeable', graded_at: t });
    const [histEntry, histExit] = await Promise.all([priceAt(tr, tr.entry_at), priceAt(tr, d.review_at)]).catch(() => [null, null]);
    let entry = tr.entry, exit = null, source = null;
    if (Number.isFinite(histExit)) { exit = histExit; source = 'history'; if (histEntry > 0) entry = histEntry; }
    else if (t - d.review_at <= d.horizon_hours * 900) { exit = await price(tr).catch(() => null); source = 'live'; if (!Number.isFinite(exit)) return { status: 'waiting' }; }
    const g = gradeMove({ entry, exit, direction: tr.direction === 'down' ? -1 : 1, cost_bps: d.cost_bps });
    return store(g ? { status: g.hit ? 'hit' : 'miss', graded_at: t, entry, exit, move: g.move, price_source: source } : { status: 'missed', graded_at: t });
  }

  /** The idea's Beta-Bernoulli record from its evidence source: a trigger's attributed hits, a hypothesis's forward fires, or the decision's grade (older cards: the tracked move). */
  async function confidenceOf(idea) {
    if (idea.trigger) return { source: 'trigger', ...recordOf(reputation(idea.trigger)) ?? lifecycleStatus({ hits: 0, n: 0 }) };
    if (idea.hypothesis_id) { const g = await research.grade({ id: idea.hypothesis_id }).catch(() => null), o = g?.out_of_sample; if (o && Number.isFinite(o.fires)) return { source: 'hypothesis', ...lifecycleStatus({ hits: Math.round((o.hit_rate ?? 0) * o.fires), n: o.fires, base: o.base_rate }) }; }
    if (idea.decision) { const g = await gradeOf(idea); return ['hit', 'miss'].includes(g.status) ? { source: 'decision', ...lifecycleStatus({ hits: g.status === 'hit' ? 1 : 0, n: 1 }) } : { source: null, ...lifecycleStatus({ hits: 0, n: 0 }) }; }
    if (idea.tracking && sec() - idea.tracking.entry_at >= 86400) { const p = await price(idea.tracking).catch(() => null); if (Number.isFinite(p)) return { source: 'tracked', ...lifecycleStatus({ hits: (p / idea.tracking.entry - 1) * (idea.tracking.direction === 'down' ? -1 : 1) > 0 ? 1 : 0, n: 1 }) }; }
    return { source: null, ...lifecycleStatus({ hits: 0, n: 0 }) };
  }
  const getIdea = id => { const r = parse(db.prepare('SELECT * FROM ideas WHERE id=?').get(String(id ?? ''))); if (!r) throw new Error('No such idea; list_ideas shows them'); return r; };

  async function trackIdea({ id, asset, series_kind = 'crypto', direction = 'up' } = {}) {
    const idea = getIdea(id);
    if (idea.decision && (idea.tracking || sec() >= idea.decision.review_at)) throw new Error('a decision took its entry when saved');
    const entry = await price({ asset, series_kind });
    if (!Number.isFinite(entry)) throw new Error(`no price for ${asset}`);
    const tracking = { asset, series_kind, direction, entry, entry_at: sec() };
    db.prepare('UPDATE ideas SET tracking=? WHERE id=?').run(JSON.stringify(tracking), idea.id);
    return { kind: 'idea', idea: getIdea(idea.id), note: `Tracking ${asset} from ${entry}; the move counts in the idea's direction (${direction}).` };
  }

  async function decayCheck({ id } = {}) {
    const idea = getIdea(id), checks = [];
    if (idea.tracking) {
      const p = await price(idea.tracking).catch(() => null), move = Number.isFinite(p) ? (p / idea.tracking.entry - 1) * (idea.tracking.direction === 'down' ? -1 : 1) : null;
      checks.push({ check: 'tracked move', entry: idea.tracking.entry, now: p, move_pct: round(move * 100, 2), days: round((sec() - idea.tracking.entry_at) / 86400, 1) });
    }
    if (idea.hypothesis_id) {
      const g = await research.grade({ id: idea.hypothesis_id });
      const inLift = g.in_sample?.holdout?.lift ?? g.in_sample?.train?.lift, outLift = g.out_of_sample.lift;
      checks.push({ check: 'hypothesis out of sample', status: g.status, in_sample_lift: inLift, out_of_sample_lift: outLift, fires: g.out_of_sample.fires, decaying: Number.isFinite(inLift) && Number.isFinite(outLift) ? outLift < inLift * 0.8 : null });
    }
    const grade = await gradeOf(idea);
    if (grade) checks.push({ check: 'decision', ...grade });
    const confidence = await confidenceOf(idea);
    const verdict = confidence.status === 'deprecated' ? 'deprecated: its attributed record fell below its base rate' : ['hit', 'miss', 'missed', 'ungradeable'].includes(grade?.status) ? `${grade.status} at review` : !checks.length && !idea.trigger ? 'nothing to check: track it or link a hypothesis or trigger' : checks.some(c => c.decaying === true) ? 'decaying' : checks.some(c => c.status === 'not_supported') ? 'not supported' : checks.some(c => Number.isFinite(c.move_pct) && c.move_pct < 0) ? 'moving against' : 'holding';
    return { kind: 'idea_decay', id: idea.id, title: idea.title, checked_at: sec(), verdict, checks, confidence, note: 'Decay compares how the idea is doing now with what raised it: the tracked move since entry, and a linked hypothesis\'s out-of-sample lift against its in-sample lift (decaying below 80%).' };
  }

  async function listIdeas({ status = 'open' } = {}) {
    const rows = db.prepare(`SELECT * FROM ideas ${status === 'all' ? '' : 'WHERE status=?'} ORDER BY created_at DESC LIMIT 50`).all(...(status === 'all' ? [] : [status])).map(parse);
    const listed = await Promise.all(rows.map(async i => ({ id: i.id, title: i.title, status: i.status, created_at: i.created_at, decision: i.decision, grade: await gradeOf(i), tracking: i.tracking, hypothesis_id: i.hypothesis_id, trigger: i.trigger, tags: i.tags, shape: i.shape, confidence: await confidenceOf(i) })));
    return { kind: 'ideas', cap: MAX_OPEN_IDEAS, ideas: listed, by_size_class: sizeRecord() };
  }
  // Hits per size class over all graded decisions: a larger class should hit more often.
  const sizeRecord = () => Object.fromEntries(SIZE_CLASSES.map(c => { const r = db.prepare("SELECT COUNT(*) n, SUM(grade->>'status'='hit') k FROM ideas WHERE decision->>'size_class'=? AND grade->>'status' IN ('hit','miss')").get(c); return [c, { graded: r.n, hits: r.k ?? 0, hit_rate: r.n ? round(r.k / r.n) : null }]; }));
  /** Open ideas' ids and titles, synchronously (for the launcher). */
  const openIdeas = () => db.prepare("SELECT id, title FROM ideas WHERE status='open' ORDER BY created_at DESC LIMIT 50").all();
  function closeIdea({ id, outcome } = {}) {
    const idea = getIdea(id);
    db.prepare("UPDATE ideas SET status='closed', outcome=?, closed_at=? WHERE id=?").run(String(outcome ?? '').slice(0, 600), sec(), idea.id);
    return { kind: 'idea', idea: getIdea(idea.id) };
  }

  async function marketPulse() {
    const [ctx, top] = await Promise.allSettled([scanners.contexts(), scanners.topPrediction()]);
    const majors = ctx.status === 'fulfilled' ? ['BTC', 'ETH', 'SOL', 'HYPE'].map(c => ctx.value.find(x => x.coin === c)).filter(Boolean).map(x => ({ coin: x.coin, mark: x.mark, change_24h_pct: x.prev_day_price ? round((x.mark / x.prev_day_price - 1) * 100, 2) : null, funding_annualized: round(x.funding_hourly * 8760), open_interest_usd: Math.round(x.open_interest_usd) })) : [];
    const big = ctx.status === 'fulfilled' ? ctx.value.filter(x => x.open_interest_usd >= 5e7) : [];
    const desk = summaries();
    return { kind: 'market_pulse', observed_at: sec(), majors, funding: big.length ? { markets: big.length, positive_share: round(big.filter(x => x.funding_hourly > 0).length / big.length, 3), mean_annualized: round(big.reduce((n, x) => n + x.funding_hourly * 8760, 0) / big.length) } : null,
      prediction: top.status === 'fulfilled' ? (top.value.polymarket?.events || []).slice(0, 3).map(e => ({ title: e.title, lead: e.lead?.outcome ?? e.lead?.question, price: e.lead?.price, volume_24h: e.volume_24h })) : [],
      desk: { ...desk, open_ideas: db.prepare("SELECT COUNT(*) n FROM ideas WHERE status='open'").get().n },
      errors: [ctx, top].filter(r => r.status === 'rejected').map(r => String(r.reason?.message || r.reason).slice(0, 160)),
      note: 'A live snapshot: Hyperliquid perps for prices and funding (perp marks, not spot), Polymarket\'s most traded events, and this desk\'s watches, alerts and ideas. Not the saved-signal pulse (research_market_pulse).' };
  }

  const schema = (props, required = []) => ({ type: 'object', properties: props, required, additionalProperties: false });
  const tools = () => [
    { name: 'propose_ideas', description: 'Scan live sources for research ideas worth a look: funding spreads between venues and funding extremes with open interest behind them (perps), a supply-rate gap (lending), cross-venue prediction gaps (prediction, slow), frozen hypotheses holding out of sample (series), and the flow screener\'s recent threshold crossings with each trigger\'s forward record (flow). Each comes with evidence, a test and what would invalidate it; nothing is saved.', inputSchema: schema({ focus: { type: 'string', enum: ['all', 'perps', 'flow', 'lending', 'prediction', 'series'] }, limit: { type: 'integer', minimum: 1, maximum: 10 } }), handler: proposeIdeas },
    { name: 'idea_card', description: 'Save an idea as a decision: selection (what is traded, which side), size_class (relative conviction, never an order), horizon_hours; with asset and direction it is graded on the price at its review date. Also title, thesis, what would invalidate it, preconditions, steps, rationale, success and failure patterns, its evidence and the test that checks it, and its evidence source (a frozen hypothesis id or a flow trigger key). Duplicates are refused; the book is capped. Only when the person asks to keep or save an idea.', inputSchema: schema({ selection: { type: 'string', maxLength: 200 }, size_class: { type: 'string', enum: SIZE_CLASSES }, horizon_hours: { type: 'number', minimum: 0.25, maximum: MAX_HORIZON_HOURS }, asset: { type: 'string', maxLength: 32 }, series_kind: { type: 'string', enum: KINDS }, direction: { type: 'string', enum: ['up', 'down'] }, cost_bps: { type: 'number', minimum: 0, maximum: 1000 }, preconditions: { type: 'array', items: { type: 'string', maxLength: 300 }, maxItems: 6 }, steps: { type: 'array', items: { type: 'string', maxLength: 300 }, maxItems: 6 }, rationale: { type: 'string', maxLength: 600 }, success_patterns: { type: 'array', items: { type: 'string', maxLength: 300 }, maxItems: 6 }, failure_patterns: { type: 'array', items: { type: 'string', maxLength: 300 }, maxItems: 6 }, trigger: { type: 'string', maxLength: 120 }, title: { type: 'string', maxLength: 160 }, thesis: { type: 'string', maxLength: 1200 }, invalidation: { type: 'string', maxLength: 600 }, evidence: { type: 'array', maxItems: 8 }, test: { type: 'object' }, tags: { type: 'array', items: { type: 'string', maxLength: 30 }, maxItems: 8 }, hypothesis_id: { type: 'string', maxLength: 64 } }, ['title', 'thesis', 'selection', 'size_class', 'horizon_hours']), handler: ideaCard },
    { name: 'track_idea', description: 'Track a saved idea against a price: records the entry value now (asset and series_kind: crypto, perp, equity, fx, rate) and the direction the idea expects.', inputSchema: schema({ id: { type: 'string', maxLength: 64 }, asset: { type: 'string', maxLength: 32 }, series_kind: { type: 'string', enum: ['crypto', 'perp', 'equity', 'fx', 'rate'] }, direction: { type: 'string', enum: ['up', 'down'] } }, ['id', 'asset']), handler: trackIdea },
    { name: 'decay_check', description: 'Check whether a saved idea still holds: the tracked move since entry and a linked hypothesis\'s out-of-sample lift against its in-sample lift, with a verdict (holding, moving against, decaying, not supported).', inputSchema: schema({ id: { type: 'string', maxLength: 64 } }, ['id']), handler: decayCheck },
    { name: 'list_ideas', description: 'List saved ideas (open, closed or all) with each decision\'s grade and hits per size class.', inputSchema: schema({ status: { type: 'string', enum: ['open', 'closed', 'all'] } }), handler: listIdeas },
    { name: 'close_idea', description: 'Close a saved idea with its outcome. Only when asked.', inputSchema: schema({ id: { type: 'string', maxLength: 64 }, outcome: { type: 'string', maxLength: 600 } }, ['id']), handler: closeIdea },
    { name: 'market_pulse', description: 'A live cross-venue snapshot: BTC, ETH, SOL and HYPE perp marks with 24 h change, funding and open interest, the funding regime across large perps, Polymarket\'s most traded events, and this desk\'s watches, alerts and open ideas.', inputSchema: schema({}), handler: marketPulse },
  ];
  return { tools, proposeIdeas, ideaCard, trackIdea, decayCheck, listIdeas, openIdeas, marketPulse, summary: () => ({ open_ideas: db.prepare("SELECT COUNT(*) n FROM ideas WHERE status='open'").get().n }), close: () => db.close() };
}
