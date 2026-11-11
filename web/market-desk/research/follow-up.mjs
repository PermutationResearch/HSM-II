// Follow-ups (owner, 2026-11-11): comprehension reads the thread, authorization reads only the latest message.
// A short, elliptical turn ("BTC", "Bearish", "and eth?") is routed with the last user messages of the thread, so the
// playbook and tool groups follow the conversation, and the answer opens with the reading it assumed. Clarifying is
// the loop's own call with the whole history visible; nothing before the loop asks back. Authorization (the write
// gates) keeps the latest message alone: history never widens what a turn may save, watch or change.
const SHORT = 4;

/** Routing text and the per-turn note for a follow-up; null when the turn stands on its own. */
export function followUp({ question, priorUser = [] }) {
  const q = String(question ?? '').trim(), words = q.split(/\s+/).filter(Boolean).length, prior = priorUser.map(t => String(t ?? '').trim()).filter(Boolean);
  if (!prior.length || words >= SHORT) return null;
  return {
    routingQuestion: [...prior.slice(-2), q].join('\n'),
    note: 'This message is a short follow-up. Read it with the earlier turns, open with one line stating the reading you assumed (for example "Reading this as a bearish view on the November 27 BTC expiry you asked about."), then do the work that reading needs: run the lookups or pricing for it again, never offer to. Ask the person only when a wrong reading would save, watch or change something.',
  };
}
