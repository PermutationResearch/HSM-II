import test from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn } from '../core/local-research-agent.mjs';

test('an explicitly named watch can be stopped by its resolved ID, but another cannot', async () => {
  const stopped = [];
  const tools = [
    { name: 'list_watches', description: 'List', inputSchema: { type: 'object', properties: {} }, handler: () => ({ watches: [{ id: 'uuid-one', name: 'BTC alert test' }, { id: 'uuid-two', name: 'ETH alert test' }] }) },
    { name: 'stop_watch', description: 'Stop', inputSchema: { type: 'object', properties: { id: { type: 'string' } } }, handler: ({ id }) => { stopped.push(id); return {}; } },
  ];
  for (const id of ['uuid-one', 'uuid-two']) {
    let turn = 0;
    await runAgentTurn({ question: 'Stop the watch named BTC alert test.', tools, emit: () => {}, modelCall: async () => ++turn === 1 ? { tool_calls: [{ function: { name: 'stop_watch', arguments: { id } } }] } : { content: 'Done.' } });
  }
  assert.deepEqual(stopped, ['uuid-one']);
});
