// A short follow-up keeps the conversation's playbook: comprehension reads the thread (routingQuestion), while the
// write gates still read only the latest message (authorizationQuestion) (owner, 2026-11-11).
import test from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn } from '../core/local-research-agent.mjs';

async function playbookFor(args) {
  const events = [];
  await runAgentTurn({ ...args, tools: [], emit: e => events.push(e), modelCall: async () => ({ content: 'No figures here.', tool_calls: [] }) });
  return events.find(e => e.type === 'playbook')?.id ?? null;
}

test('the playbook follows the routing text, not the bare follow-up', async () => {
  const question = 'why is the most negative one so negative';
  assert.equal(await playbookFor({ question }), null, 'alone, the follow-up names no playbook');
  assert.equal(await playbookFor({ question, routingQuestion: `is funding crazy anywhere on hyperliquid\n${question}` }), 'funding');
});
