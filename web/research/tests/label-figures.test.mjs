// Bucket labels (live, 2026-11-13, "Check unemployment markets on Polymarket"): outcome names like "4.4%" came back as
// "(unverified figure)" or were rewritten into "at most a few percent", because the check knew only numeric fields.
// A number quoted verbatim from a label in this turn's results (a title, question, outcome name) is a name, not a claim.
import test from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn } from '../core/local-research-agent.mjs';
import { PARTIAL_ANSWER } from '../core/claim-check.mjs';

async function answer(text) {
  const tools = [{ name: 'search_polymarket', description: 'Polymarket.', inputSchema: { type: 'object', properties: { query: { type: 'string' } }, additionalProperties: true },
    handler: () => ({ kind: 'prediction_search', events: [{ title: 'November 2026 Unemployment Rate', markets: [{ question: 'Will the unemployment rate be 4.4%?', groupItemTitle: '4.4%', best_bid: 0.16, best_ask: 0.19 }, { question: 'Will the unemployment rate be ≥4.6%?', groupItemTitle: '≥4.6%', best_bid: 0.09, best_ask: 0.1 }] }] }) }];
  let out = '', step = 0;
  await runAgentTurn({ question: 'Check unemployment markets on Polymarket', toolMap: false, tools, emit: e => { if (e.type === 'answer') out = e.text; },
    modelCall: async ({ messages }) => /Rewrite one sentence/.test(messages.at(-1)?.content ?? '') ? { content: '' } : step++ === 0 ? { content: '', tool_calls: [{ function: { name: 'search_polymarket', arguments: { query: 'unemployment' } } }] } : { content: text } });
  return out;
}

test('a bucket label quoted from the results is kept as written', async () => {
  const out = await answer('The 4.4% bucket is the most traded, and the ≥4.6% bucket is cheaper.');
  assert.doesNotMatch(out, PARTIAL_ANSWER, out);
  assert.match(out, /The 4\.4% bucket is the most traded, and the ≥4\.6% bucket is cheaper/);
});

test('a figure that is not in any label is still checked', async () => {
  assert.match(await answer('Unemployment will land at 4.9%.'), PARTIAL_ANSWER);
});
