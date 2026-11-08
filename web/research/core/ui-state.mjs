// UI state the agent can read (2026-11-08). With each question the chat sends what this conversation shows: its cards
// and charts in order, each with the tool that made it, a saved card's id and the evidence handle of its data, and the
// dashboard last opened. The agent gets it as a short list, so "remove the second one", "make this a dashboard" and
// "compare with the chart above" have a referent. It is the page's own description of itself: names and ids, never
// figures, and it is checked here before it reaches the model.
const ID = /^[A-Za-z0-9_.:-]{1,80}$/;
const text = (v, n) => (typeof v === 'string' ? v.replace(/[\u0000-\u001f\s]+/g, ' ').trim().slice(0, n) : null);

/** Keep only well-formed items, newest 20, with short plain strings. */
export function checkUiState(input) {
  if (!input || typeof input !== 'object') return null;
  const items = (Array.isArray(input.items) ? input.items : []).slice(-20).map((x, i) => ({
    n: i + 1, turn: Number.isInteger(x?.turn) && x.turn > 0 && x.turn < 10000 ? x.turn : null, kind: text(x?.kind, 40), title: text(x?.title, 120), tool: ID.test(String(x?.tool ?? '')) ? x.tool : null,
    card_id: ID.test(String(x?.card_id ?? '')) ? x.card_id : null, evidence_id: /^ev_[0-9a-f]{16}$/.test(String(x?.evidence_id ?? '')) ? x.evidence_id : null, dashboard: text(x?.dashboard, 60),
  })).filter(x => x.kind || x.title);
  const dashboard = text(input.open_dashboard, 60);
  return items.length || dashboard ? { items, open_dashboard: dashboard } : null;
}

/** The system message: what the person sees, newest last, and how to resolve references to it. */
export function uiStateText(state) {
  const s = checkUiState(state);
  if (!s) return null;
  const lines = s.items.map(x => `${x.n}. ${x.title || x.kind}${x.kind && x.title ? ` (${x.kind})` : ''}${x.tool ? ` — from ${x.tool}` : ''}${x.card_id ? `, saved card ${x.card_id}${x.dashboard ? ` on ${x.dashboard}` : ''}` : ''}${x.evidence_id ? `, data ${x.evidence_id}` : ''}${x.turn ? `, turn ${x.turn}` : ''}`);
  return [`What the person sees in this conversation, oldest first (${s.items.length} item${s.items.length === 1 ? '' : 's'}):`, ...lines,
    ...(s.open_dashboard ? [`Dashboard last opened: ${s.open_dashboard}.`] : []),
    'Resolve "this", "the second one", "the chart above" against this list (above = the newest). A saved card is changed with its card id (remove_card, move_card, update_card); an unsaved one is saved first with create_card from the same source. To reuse an item\'s data, zoom_evidence its data handle instead of calling the tool again. If a reference is ambiguous, ask which one.'].join('\n');
}
