// The desk state as a maintained object (2026-11-08): carry semantic state, not transcript. Instead of each run
// re-deriving where the desk stands, one small state is updated when a run finishes and read at the start of every
// run: the desk's counts (watches, alerts, ideas, flow crossings, jobs), the latest runs with their outcome and evidence
// handles, and per asset when it was last researched and what that rested on. The thread is I/O; this is the memory.
// Handles are kept whole and figures are never restated, so the compact view loses nothing a claim needs.
// State lives in <home>/desk-state.json (0600), at most MAX_CHARS when rendered.
import { readFileSync, writeFileSync, renameSync, existsSync, chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';

export const MAX_CHARS = 1500, RECENT = 6, ASSETS = 12;
const ago = (t, now) => { const m = Math.round((now - t) / 60); return m < 90 ? `${m} min ago` : m < 2880 ? `${Math.round(m / 60)} h ago` : `${Math.round(m / 1440)} d ago`; };

export function createDeskState({ home, summaries = () => ({}), now = () => Date.now() }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'desk-state.json'), sec = () => Math.floor(now() / 1000);
  const load = () => { try { return existsSync(path) ? JSON.parse(readFileSync(path, 'utf8')) : null; } catch { return null; } };
  let state = load() ?? { updated_at: null, recent: [], assets: {}, counts: {} };

  function save() { const tmp = `${path}.tmp`; writeFileSync(tmp, JSON.stringify(state), { mode: 0o600 }); renameSync(tmp, path); chmodSync(path, 0o600); }

  /** Fold a finished run into the state. */
  function update({ question, outcome, entities = [], handles = [] }) {
    const at = sec(), h = [...new Set(handles)].slice(0, 4);
    state.recent = [{ at, question: String(question).replace(/\s+/g, ' ').slice(0, 120), outcome, entities, handles: h }, ...state.recent].slice(0, RECENT);
    for (const e of entities) state.assets[e] = { at, outcome, handles: h };
    state.assets = Object.fromEntries(Object.entries(state.assets).sort((a, b) => b[1].at - a[1].at).slice(0, ASSETS));
    try { state.counts = summaries() ?? {}; } catch { /* keep the last counts */ }
    state.updated_at = at;
    save();
    return state;
  }

  /** The state as the compact block every run starts from, within MAX_CHARS. */
  function text() {
    if (!state.updated_at) return null;
    const t = sec(), c = state.counts ?? {}, parts = [];
    const counts = [c.active_watches != null && `${c.active_watches} watches`, c.unseen_alerts && `${c.unseen_alerts} unseen alerts`, c.open_ideas != null && `${c.open_ideas} open ideas`, c.flow_crossings_1h != null && `${c.flow_crossings_1h} flow crossings in the last hour`, c.jobs_running && `${c.jobs_running} jobs running`, c.hypotheses && `${c.hypotheses} frozen hypotheses`].filter(Boolean);
    parts.push(`Desk state (maintained, updated ${ago(state.updated_at, t)}): ${counts.join(', ') || 'nothing tracked yet'}.`);
    if (state.recent.length) parts.push('Recent runs:', ...state.recent.map(r => `- ${ago(r.at, t)}: "${r.question}" → ${r.outcome}${r.handles.length ? ` [${r.handles.join(', ')}]` : ''}`));
    const assets = Object.entries(state.assets);
    if (assets.length) parts.push(`Assets last researched: ${assets.map(([e, a]) => `${e} ${ago(a.at, t)} (${a.outcome}${a.handles[0] ? `, ${a.handles[0]}` : ''})`).join('; ')}.`);
    let out = parts.join('\n');
    while (out.length > MAX_CHARS && parts.length > 2) { parts.splice(parts.length - (assets.length ? 2 : 1), 1); out = parts.join('\n'); }
    return out.slice(0, MAX_CHARS);
  }
  return { update, text, get: () => state };
}
