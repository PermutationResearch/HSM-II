import { test } from 'node:test';
import assert from 'node:assert/strict';
import { handleMcpMessage } from '../agent-mcp.mjs';
import { createReadOnlyResearchServer } from '../research-readonly-mcp.mjs';

test('research connector exposes only the approved public data tools', async () => {
  const server = createReadOnlyResearchServer();
  const listed = await handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/list' }, server);
  assert.deepEqual(listed.result.tools.map(tool => tool.name).sort(), [
    'ask_research', 'earnings_calendar', 'get_hyperliquid_candles', 'top_prediction_markets',
  ]);
  const denied = await handleMcpMessage({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'save_research_signal', arguments: {} } }, server);
  assert.ok(denied.error || denied.result?.isError, 'state-changing research tools cannot be called');
});

test('research question uses the chat harness without prior history', async () => {
  let input;
  const modelCall = async request => { input = request; return { role: 'assistant', content: 'Research response.' }; };
  const server = createReadOnlyResearchServer(undefined, { modelCall, env: {} });
  const result = await handleMcpMessage({ jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'ask_research', arguments: { question: 'Explain this research approach.' } } }, server);
  assert.equal(result.result.isError, false);
  assert.equal(result.result.structuredContent.answer, 'Research response.');
  assert.equal(input.messages.filter(message => message.role === 'user').at(-1).content, 'Explain this research approach.');
  assert.ok(!input.messages.some(message => /Untrusted conversation memory/.test(message.content || '')));
});
