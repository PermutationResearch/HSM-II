// Operational controller states, not market states or transition probabilities.
// "finished" means a response was recorded; answer quality and stop reason remain separate.
export const TURN_STATECHART = Object.freeze({
  initial: 'planned',
  active: Object.freeze({MODEL: 'model_returned', TOOL: 'collecting', RETAINED: 'evidence_retained', DRAFT: 'drafting', CHECKED: 'claim_checked', ANSWER: 'answer_ready'}),
  terminal: Object.freeze({FINISH: 'finished', FAIL: 'failed', CANCEL: 'cancelled', BLOCK: 'blocked', INTERRUPT: 'interrupted', UNKNOWN: 'unknown'}),
});

export function transitionTurn(state, event) {
  if (Object.values(TURN_STATECHART.terminal).includes(state)) return state;
  if (![TURN_STATECHART.initial, ...Object.values(TURN_STATECHART.active)].includes(state)) throw Error('Unknown turn state');
  const next = TURN_STATECHART.active[event] ?? TURN_STATECHART.terminal[event];
  if (!next) throw Error('Unknown turn transition');
  return next;
}

export function lifecycleEvent(e) {
  if (e.type === 'phase' && e.name === 'model') return 'MODEL';
  if (e.type === 'tool_progress' && e.status === 'running') return 'TOOL';
  if (e.type === 'evidence_ref' && typeof e.evidence_id === 'string') return 'RETAINED';
  if (e.type === 'answer_preview') return 'DRAFT';
  if (e.type === 'phase' && e.name === 'check') return 'CHECKED';
  if (e.type === 'answer') return 'ANSWER';
  return null;
}

export function finalTurnEvent(reason, {error, answer}) {
  if (reason === 'cancelled') return 'CANCEL';
  if (reason === 'interrupted') return 'INTERRUPT';
  if (reason === 'blocked') return 'BLOCK';
  if (reason === 'unknown') return 'UNKNOWN';
  if (error || ['truncated', 'invalid_response', 'error'].includes(reason)) return 'FAIL';
  return answer ? 'FINISH' : 'UNKNOWN';
}
