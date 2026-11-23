// The load_tools result tells the model its new tools are usable on the step that reads it (2026-11-11). It used to
// say "These tools are available from your next step"; the model reads that message on the very step it meant, and in
// the routing eval answered "I can't access the prediction-market lookup from this turn yet" with the tools listed.
import test from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn } from '../core/local-research-agent.mjs';

const tool = name => ({ name, description: `${name}.`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => ({ kind: 'x', ok: true }) });

test('the step after a load reads that its tools are callable now, with them in its tool list', async () => {
  const inputs = [];
  const script = [{ content: '', tool_calls: [{ function: { name: 'load_tools', arguments: { groups: ['prediction'], why: 'w' } } }] }, { content: 'done' }];
  await runAgentTurn({ question: 'How much can I buy of KXFEDDECISION-26DEC-H25 without moving the price?', tools: [tool('liquidity_check')], emit: () => {}, modelCall: async input => { inputs.push(input); return script[inputs.length - 1] ?? { content: 'done' }; } });
  const after = inputs[1], result = after.messages.filter(m => m.role === 'tool').map(m => String(m.content)).join('\n');
  assert.ok((after.tools || []).some(t => (t.function?.name ?? t.name) === 'liquidity_check'), 'fixture: the loaded tool is listed on the next step');
  assert.match(result, /now/, 'the load result says the tools are usable on this step');
  assert.doesNotMatch(result, /next step/, 'the load result does not push the tools to a later step');
});

// Live, 2026-11-12: a load_tools call that arrived with no arguments answered "Nothing new was loaded", and the model
// retried the same empty call until the tool-call limit. The result now says what was missing and how to call it.
test('a load_tools call that names no groups is told to name them', async () => {
  const inputs = [];
  const script = [{ content: '', tool_calls: [{ function: { name: 'load_tools', arguments: {} } }] }, { content: 'done' }];
  await runAgentTurn({ question: 'What is the most interesting option structure on ETH right now?', tools: [tool('option_chain')], emit: () => {}, modelCall: async input => { inputs.push(input); return script[inputs.length - 1] ?? { content: 'done' }; } });
  const result = inputs[1].messages.filter(m => m.role === 'tool').map(m => String(m.content)).join('\n');
  assert.match(result, /Name groups: \{\\"groups\\"/, `the result names the missing argument: ${result}`);
});
