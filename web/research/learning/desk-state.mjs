// The desk state as a maintained object (2026-11-08): carry semantic state, not transcript, and remember only what
// would vanish. A note is a bet that a later turn will need it, so the header stores derived things only: stances,
// tested rules, traps and plans, each with the evidence it rests on and whether it is confirmed (graded) or not yet.
// What the environment re-tells every turn is never stored: prices, books and balances are re-fetched, and the desk's
// counts are read live when the header is rendered. Recent runs and assets stay as links (trace and evidence handles),
// not content. The dreaming pass (dream.mjs) derives, promotes and demotes entries; demoted ones leave a link in the
// archive. State lives in <home>/desk-state.json (0600); the rendered header stays within MAX_CHARS.
import { readFileSync, writeFileSync, renameSync, existsSync, chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';

export const MAX_CHARS = 1500, RECENT = 4, ASSETS = 10, ARCHIVE = 60;
export const KINDS = Object.freeze(['stance', 'rule', 'trap', 'plan']);
const ago = (t, now) => { const m = Math.round((now - t) / 60); return m < 90 ? `${m} min ago` : m < 2880 ? `${Math.round(m / 60)} h ago` : `${Math.round(m / 1440)} d ago`; };

export function createDeskState({ home, summaries = () => ({}), now = () => Date.now() }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'desk-state.json'), sec = () => Math.floor(now() / 1000);
  const load = () => { try { return existsSync(path) ? JSON.parse(readFileSync(path, 'utf8')) : null; } catch { return null; } };
  const loaded = load();
  let state = { updated_at: null, entries: [], archive: [], recent: [], assets: {}, ...(loaded ?? {}) };
  delete state.counts; // counts were once stored; they are read live now

  function save() { const tmp = `${path}.tmp`; writeFileSync(tmp, JSON.stringify(state), { mode: 0o600 }); renameSync(tmp, path); chmodSync(path, 0o600); }

  /** Fold a finished run in as links: the run and the assets it touched, with the handles they rest on. */
  function update({ question, outcome, entities = [], handles = [], trace_id = null }) {
    const at = sec(), h = [...new Set(handles)].slice(0, 3);
    state.recent = [{ at, trace_id, question: String(question).replace(/\s+/g, ' ').slice(0, 90), outcome, handles: h }, ...state.recent].slice(0, RECENT);
    for (const e of entities) state.assets[e] = { at, outcome, handle: h[0] ?? null };
    state.assets = Object.fromEntries(Object.entries(state.assets).sort((a, b) => b[1].at - a[1].at).slice(0, ASSETS));
    state.updated_at = at;
    save();
    return state;
  }

  /** Add or refresh a derived entry. No evidence, no entry; confirmed means graded. */
  function note({ key, kind, text, evidence = [], status = 'unconfirmed', source = null }) {
    if (!key || !KINDS.includes(kind)) throw new Error(`an entry needs a key and a kind (${KINDS.join(', ')})`);
    if (!Array.isArray(evidence) || !evidence.length) throw new Error('no provenance, no entry: an entry carries the evidence it rests on');
    if (!['confirmed', 'unconfirmed'].includes(status)) throw new Error('status is confirmed or unconfirmed');
    const at = sec(), prev = state.entries.find(e => e.key === key), entry = { key, kind, text: String(text).replace(/\s+/g, ' ').trim().slice(0, 220), evidence: [...new Set(evidence.map(String))].slice(0, 4), status, source, at: prev?.at ?? at, seen: at };
    state.entries = [entry, ...state.entries.filter(e => e.key !== key)];
    state.archive = state.archive.filter(a => a.key !== key);
    state.updated_at = at;
    save();
    return entry;
  }
  /** Move an entry out of the header, leaving a link and the reason. */
  function demote(key, why) {
    const e = state.entries.find(x => x.key === key);
    if (!e) return null;
    state.entries = state.entries.filter(x => x.key !== key);
    state.archive = [{ key, kind: e.kind, text: e.text.slice(0, 80), status: e.status, demoted_at: sec(), why: String(why).slice(0, 120) }, ...state.archive].slice(0, ARCHIVE);
    state.updated_at = sec();
    save();
    return e;
  }

  /** The header every run starts from: live counts, confirmed entries first, then unconfirmed, then links; bounded. */
  function text() {
    const live = (() => { try { return summaries() ?? {}; } catch { return {}; } })();
    if (!state.updated_at && !state.entries.length && !live.in_flight?.length) return null;
    const t = sec(), c = live;
    const counts = [c.active_watches != null && `${c.active_watches} watches`, c.unseen_alerts && `${c.unseen_alerts} unseen alerts`, c.open_ideas != null && `${c.open_ideas} open ideas`, c.flow_crossings_1h != null && `${c.flow_crossings_1h} flow crossings in the last hour`, c.jobs_running && `${c.jobs_running} jobs running`].filter(Boolean);
    const line = e => `- [${e.kind}${e.status === 'confirmed' ? ', confirmed' : ', unconfirmed'}] ${e.text} (${e.evidence.join(', ')})`;
    const confirmed = state.entries.filter(e => e.status === 'confirmed'), open = state.entries.filter(e => e.status !== 'confirmed');
    const sections = [
      [`Desk state (derived; prices, books and balances are re-fetched, never remembered). Now: ${counts.join(', ') || 'nothing tracked'}.`],
      confirmed.length ? ['Confirmed (graded):', ...confirmed.map(line)] : [],
      open.length ? ['Not yet confirmed:', ...open.map(line)] : [],
      state.recent.length ? ['Recent runs:', ...state.recent.map(r => `- ${ago(r.at, t)}: "${r.question}" → ${r.outcome}${r.handles.length ? ` [${r.handles.join(', ')}]` : ''}`)] : [],
      Object.keys(state.assets).length ? [`Assets last researched: ${Object.entries(state.assets).map(([e, a]) => `${e} ${ago(a.at, t)}${a.handle ? ` (${a.handle})` : ''}`).join('; ')}.`] : [],
      state.archive.length ? [`Archived: ${state.archive.length} entries (asset_memory and the dream log hold them).`] : [],
      // Background tasks still open at run start (brief §15 step 4); check_async_task reads one.
      live.in_flight?.length ? ['In flight:', ...live.in_flight.slice(0, 6).map(l => `- ${l}`)] : [],
    ];
    // Bound it by dropping whole lines, least important first: assets, then old runs, then unconfirmed entries; confirmed stay.
    const flat = () => sections.flat().join('\n');
    for (const i of [4, 3, 2]) while (flat().length > MAX_CHARS && sections[i].length) { sections[i].pop(); if (sections[i].length === 1 && i !== 4) sections[i] = []; }
    while (flat().length > MAX_CHARS && sections[1].length > 1) sections[1].pop();
    return flat();
  }
  return { update, note, demote, text, get: () => state, entries: () => state.entries, archive: () => state.archive };
}
