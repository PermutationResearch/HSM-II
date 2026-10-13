// Post-mortem drafts: after an accepted call closes, an agent compares what happened with the thesis, falsifier and
// the owner's pre-mortem, and suggests mistake tags. It only drafts. A suggested tag reaches the journal (and so the
// next checklist) only when the owner confirms it; the agent never tags, never restates the outcome and never
// decides anything. Outcomes, prices and excursions come from the journal and the harness store, not the agent.
import { MISTAKE_TAGS } from './harness-council.mjs';

export const POSTMORTEMS_SCHEMA = 'council-postmortems/v1';
export const MAX_DRAFTS_PER_RUN = 20;
const MAX_TAGS_PER_DRAFT = 5;
const WINDOW_PAD_S = 3600;
const PRE_MORTEM_CHECKS = ['came_true', 'did_not', 'unclear'];
const DRAFT_FIELDS = new Set(['call_id', 'summary', 'what_happened', 'pre_mortem_check', 'suggested_tags', 'lesson']);
const FORBIDDEN = {
  tags: 'agents suggest tags; only the owner applies them', apply: 'only the owner applies tags', confirmed: 'only the owner confirms',
  realized_pct: 'the outcome comes from the journal', entry_price: 'prices come from the journal', exit_price: 'prices come from the journal',
  owner_action: 'only the owner decides', verdict: 'agents do not set verdicts',
};
const SHARED_KINDS = new Set(['futures']);

const SCHEMA = `
CREATE TABLE IF NOT EXISTS council_postmortems (
  id INTEGER PRIMARY KEY, call_id INTEGER NOT NULL REFERENCES council_calls(id), at REAL NOT NULL, agent TEXT NOT NULL,
  run_id TEXT NOT NULL, status TEXT NOT NULL, draft TEXT NOT NULL, reviewed_at REAL, confirmed_tags TEXT, review_note TEXT,
  UNIQUE (call_id, run_id));`;

const text = (value, max) => typeof value === 'string' && value.trim() && value.length <= max;

export function createPostmortems(store, council) {
  const { db } = store;
  db.exec(SCHEMA);
  const hydrate = r => ({ ...r, draft: JSON.parse(r.draft), confirmed_tags: r.confirmed_tags ? JSON.parse(r.confirmed_tags) : null });
  const byId = id => {
    const r = db.prepare('SELECT * FROM council_postmortems WHERE id = ?').get(id);
    if (!r) throw new Error(`no post-mortem draft ${id}`);
    return hydrate(r);
  };
  const closedCall = id => {
    const c = council.get(id);
    if (c.owner_action !== 'accepted' || !c.closed_at) throw new Error(`call ${id} is not an accepted, closed call`);
    return c;
  };
  const windowOf = c => ({ from: c.owner_at - WINDOW_PAD_S, to: c.closed_at + WINDOW_PAD_S });

  const api = {
    /** Accepted, closed calls with no post-mortem yet (one per call; a dismissed draft is not redrafted). */
    pending() {
      return db.prepare(`SELECT id FROM council_calls c WHERE owner_action = 'accepted' AND closed_at IS NOT NULL
          AND NOT EXISTS (SELECT 1 FROM council_postmortems p WHERE p.call_id = c.id)
        ORDER BY closed_at`).all().map(r => r.id);
    },

    /**
     * What the agent may read for one closed call: the call as decided, its outcome, and the symbol's market
     * observations from an hour before the decision to an hour after the close, with the ids a tag must cite.
     */
    context(id, at) {
      const c = closedCall(id);
      const w = windowOf(c);
      const known = Math.min(at, w.to);
      const rows = [...['quote', 'pool', 'momentum', 'thelma'].flatMap(kind => store.history(kind, c.symbol, known, w.from)),
        ...store.keys('futures', known, w.from).flatMap(key => store.history('futures', key, known, w.from))];
      const held = store.history('quote', c.symbol, c.closed_at, c.owner_at).map(r => r.value.mid).filter(v => v > 0);
      const sign = c.side === 'sell' ? -1 : 1;
      const move = mid => Math.round(sign * (mid / c.entry_price - 1) * 1e6) / 1e4;
      return {
        call: { id: c.id, symbol: c.symbol, side: c.side, signal: c.signal, source: c.source, thesis: c.thesis, falsifier: c.falsifier,
          confidence: c.confidence, verdict: c.verdict, pre_mortem: c.pre_mortem, debate: c.roles, decided_at: c.owner_at, closed_at: c.closed_at,
          entry_price: c.entry_price, exit_price: c.exit_price, realized_pct: c.realized_pct, existing_tags: c.tags },
        excursions: held.length
          ? { basis: 'Robinhood quote mids from the harness store against the entry price', samples: held.length,
            worst_pct: Math.min(...held.map(move)), best_pct: Math.max(...held.map(move)) }
          : { basis: 'no quotes observed while the call was held', samples: 0, worst_pct: null, best_pct: null },
        observations: rows.map(({ id: oid, source, kind, key, observed_at, fetched_at, value }) => ({ id: oid, source, kind, key, observed_at, fetched_at, value })),
      };
    },

    /** Validates and stores an agent's drafts. Idempotent per (call, run). */
    ingest(payload, { at }) {
      if (!payload || payload.schema !== POSTMORTEMS_SCHEMA) throw new Error(`post-mortems must use schema ${POSTMORTEMS_SCHEMA}`);
      if (typeof payload.agent !== 'string' || !/^[a-z0-9][a-z0-9_-]{0,47}$/.test(payload.agent)) throw new Error('agent must be a short lower-case name');
      if (typeof payload.run_id !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(payload.run_id)) throw new Error('run_id is required');
      if (!Array.isArray(payload.drafts)) throw new Error('drafts must be a list');
      if (payload.drafts.length > MAX_DRAFTS_PER_RUN) throw new Error(`at most ${MAX_DRAFTS_PER_RUN} drafts per run`);
      const lookup = db.prepare('SELECT id, kind, key, observed_at, fetched_at FROM observations WHERE id = ?');
      const recorded = [], rejected = [], skipped = [];
      for (const [index, raw] of payload.drafts.entries()) {
        const reasons = [];
        if (!raw || typeof raw !== 'object' || Array.isArray(raw)) { rejected.push({ index, reasons: ['draft must be an object'] }); continue; }
        for (const key of Object.keys(raw)) {
          if (Object.hasOwn(FORBIDDEN, key)) reasons.push(`${key} refused: ${FORBIDDEN[key]}`);
          else if (!DRAFT_FIELDS.has(key)) reasons.push(`unknown field ${key}`);
        }
        let call = null;
        try { call = closedCall(raw.call_id); } catch (failure) { reasons.push(failure.message); }
        if (!text(raw.summary, 600)) reasons.push('summary is required (at most 600 characters)');
        if (!text(raw.what_happened, 800)) reasons.push('what_happened is required (at most 800 characters)');
        if (!text(raw.lesson, 300)) reasons.push('lesson is required (at most 300 characters)');
        if (!PRE_MORTEM_CHECKS.includes(raw.pre_mortem_check)) reasons.push(`pre_mortem_check must be one of ${PRE_MORTEM_CHECKS.join(', ')}`);
        if (raw.suggested_tags !== undefined && !Array.isArray(raw.suggested_tags)) reasons.push('suggested_tags must be a list');
        if (reasons.length) { rejected.push({ index, call_id: raw.call_id ?? null, reasons }); continue; }
        if (db.prepare('SELECT 1 FROM council_postmortems WHERE call_id = ?').get(call.id)) {
          skipped.push({ index, call_id: call.id, reason: 'this call already has a post-mortem draft' });
          continue;
        }

        const w = windowOf(call), own = new Set(call.evidence), tags = [], dropped = [];
        for (const [i, s] of (raw.suggested_tags ?? []).slice(0, MAX_TAGS_PER_DRAFT).entries()) {
          const label = `suggested_tags[${i}]`;
          if (!s || !Object.hasOwn(MISTAKE_TAGS, s.tag)) { dropped.push(`${label}: unknown tag ${s?.tag}`); continue; }
          if (!text(s.why, 300)) { dropped.push(`${label}: why is required`); continue; }
          if (tags.some(t => t.tag === s.tag)) { dropped.push(`${label}: duplicate ${s.tag}`); continue; }
          const ids = Array.isArray(s.evidence) ? s.evidence : [];
          if (!ids.length || !ids.every(Number.isInteger)) { dropped.push(`${label}: ${s.tag} cites no observation ids`); continue; }
          const problems = [];
          for (const id of ids) {
            if (own.has(id)) continue; // the call's own evidence
            const o = lookup.get(id);
            if (!o) problems.push(`observation ${id} does not exist`);
            else if (o.fetched_at > at) problems.push(`observation ${id} was not known yet`);
            else if (o.key !== call.symbol && !SHARED_KINDS.has(o.kind)) problems.push(`observation ${id} is about ${o.key}, not ${call.symbol}`);
            else if (o.observed_at < w.from || o.observed_at > w.to) problems.push(`observation ${id} is outside the call's window`);
          }
          if (problems.length) { dropped.push(`${label}: ${problems.join('; ')}`); continue; }
          tags.push({ tag: s.tag, why: s.why.trim(), evidence: [...new Set(ids)] });
        }
        if ((raw.suggested_tags ?? []).length > MAX_TAGS_PER_DRAFT) dropped.push(`only the first ${MAX_TAGS_PER_DRAFT} suggested tags are read`);
        const draft = { summary: raw.summary.trim(), what_happened: raw.what_happened.trim(), lesson: raw.lesson.trim(),
          pre_mortem_check: raw.pre_mortem_check, suggested_tags: tags, dropped };
        const id = Number(db.prepare(`INSERT INTO council_postmortems (call_id, at, agent, run_id, status, draft) VALUES (?, ?, ?, ?, 'draft', ?)`)
          .run(call.id, at, payload.agent, payload.run_id, JSON.stringify(draft)).lastInsertRowid);
        recorded.push({ id, call_id: call.id, suggested: tags.map(t => t.tag), dropped });
      }
      return { run_id: payload.run_id, agent: payload.agent, at, recorded, rejected, skipped };
    },

    drafts() {
      return db.prepare("SELECT * FROM council_postmortems WHERE status = 'draft' ORDER BY id").all().map(hydrate);
    },
    get: byId,

    /** The owner applies some, all or none of the suggested tags. Only suggested tags can be confirmed here. */
    confirm(id, { tags = [], note = '', at }) {
      const d = byId(id);
      if (d.status !== 'draft') throw new Error(`draft ${id} is already ${d.status}`);
      const suggested = new Map(d.draft.suggested_tags.map(t => [t.tag, t]));
      const unknown = tags.filter(t => !suggested.has(t));
      if (unknown.length) throw new Error(`not suggested in this draft: ${unknown.join(', ')} (add your own with: tag ${d.call_id} <tag>)`);
      for (const tag of new Set(tags)) {
        council.tag(d.call_id, tag, { note: `${note.trim() || suggested.get(tag).why} (confirmed by the owner from draft ${id})`, at });
      }
      db.prepare("UPDATE council_postmortems SET status = 'confirmed', reviewed_at = ?, confirmed_tags = ?, review_note = ? WHERE id = ?")
        .run(at, JSON.stringify([...new Set(tags)]), note, id);
      return byId(id);
    },

    dismiss(id, { at, reason = '' }) {
      const d = byId(id);
      if (d.status !== 'draft') throw new Error(`draft ${id} is already ${d.status}`);
      db.prepare("UPDATE council_postmortems SET status = 'dismissed', reviewed_at = ?, review_note = ? WHERE id = ?").run(at, reason, id);
      return byId(id);
    },
  };
  return api;
}
