// The result says what the reader already sees (2026-11-11). The host derives it from the renderer catalog; the agent
// only attaches it, so the model can spend its answer on what the card cannot show instead of obeying a prompt rule.
import test from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn } from '../core/local-research-agent.mjs';

const funding = () => ({
  name: 'get_funding',
  description: 'Funding',
  inputSchema: { type: 'object', properties: {} },
  handler: () => ({ kind: 'perp_funding', venue: 'hl', symbol: 'BTC', current: { rate: 0.01 }, history: [] }),
});

test('a tool result carries the card and fields the reader already sees', async () => {
  let step = 0, result;
  await runAgentTurn({
    toolMap: false,
    question: 'Is funding rich?',
    tools: [funding()],
    shown: () => ({ card: 'perp_funding', purpose: 'Funding chart', fields: 'current.rate, history' }),
    emit: () => {},
    modelCall: async ({ messages }) => {
      if (step++ === 0) return { tool_calls: [{ function: { name: 'get_funding', arguments: {} } }] };
      result = JSON.parse(messages.at(-1).content);
      return { content: 'Funding is small.' };
    },
  });
  assert.deepEqual(result.shown, { card: 'perp_funding', purpose: 'Funding chart', fields: 'current.rate, history' });
});

test('a result without a known renderer adds no shown fact', async () => {
  let step = 0, result;
  await runAgentTurn({
    toolMap: false,
    question: 'Is funding rich?',
    tools: [funding()],
    emit: () => {},
    modelCall: async ({ messages }) => {
      if (step++ === 0) return { tool_calls: [{ function: { name: 'get_funding', arguments: {} } }] };
      result = JSON.parse(messages.at(-1).content);
      return { content: 'Funding is small.' };
    },
  });
  assert.ok(!('shown' in result), 'no fact is invented when the host passes no renderer');
});
