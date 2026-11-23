// Frozen-tool-result replay cases (2026-11-12). Each case names an evidence handle that already holds the exact tool
// payload, the question asked of it, and the figure the answer must reproduce. These are not owner product cases
// (`eval/product-cases.mjs`); that file stays owner-written and empty. This set exists so a harness change can be
// scored against the same bytes, including the repair calls the claim check makes.
//   { id, product: 'trenches'|'pinechart'|'thelma', evidence_id, question, tool, args, path, value }
export const REPLAY_CASES = Object.freeze([
  { id: 'thelma-aapl-return', product: 'thelma', panel_id: 'thelma-2026-11-10', evidence_id: 'ev_79fbd5db54eb0f6c', tool: 'get_thelma_panel', args: {},
    question: 'Using the THELMA panel as of 2026-11-10, what is AAPL\'s expected return in percent?', path: 'targets.0.expected_return_pct', value: 17.75 },
  { id: 'thelma-aapl-weighted', product: 'thelma', panel_id: 'thelma-2026-11-10', evidence_id: 'ev_79fbd5db54eb0f6c', tool: 'get_thelma_panel', args: {},
    question: 'Using the THELMA panel as of 2026-11-10, what is AAPL\'s probability-weighted return in percent?', path: 'targets.0.probability_weighted_return_pct', value: 29.69 },
  { id: 'thelma-aapl-score', product: 'thelma', panel_id: 'thelma-2026-11-10', evidence_id: 'ev_79fbd5db54eb0f6c', tool: 'get_thelma_panel', args: {},
    question: 'Using the THELMA panel as of 2026-11-10, what is AAPL\'s company score?', path: 'targets.0.company_score', value: 71.28 },
  { id: 'thelma-universe', product: 'thelma', panel_id: 'thelma-2026-11-10', evidence_id: 'ev_79fbd5db54eb0f6c', tool: 'get_thelma_panel', args: {},
    question: 'Using the THELMA panel as of 2026-11-10, how many names does its universe cover?', path: 'universe', value: 64 },
]);
