import assert from 'node:assert/strict';
import { test } from 'node:test';
import { codexAdapter } from './providers/codex.js';
import { claudeCodeAdapter } from './providers/claude-code.js';

test('Codex JSON events preserve assistant output and provider turn usage', () => {
  assert.deepEqual(codexAdapter.translate(JSON.stringify({
    type: 'item.completed', item: { type: 'agent_message', text: 'Verified the change.' },
  })), [{ type: 'text_delta', text: 'Verified the change.' }]);
  assert.deepEqual(codexAdapter.translate(JSON.stringify({
    type: 'turn.completed', usage: { input_tokens: 120, cached_input_tokens: 80, output_tokens: 12 },
  })), [{ type: 'usage', usage_id: 'codex-exec-turn', input_tokens: 120,
    cached_input_tokens: 80, output_tokens: 12, cost_usd: null, source: 'provider_reported' }]);
  assert.deepEqual(codexAdapter.translate('{"type":"thread.started","thread_id":"thread-1"}'), []);
});

test('Claude terminal usage carries reported cost and a stable result identity', () => {
  assert.deepEqual(claudeCodeAdapter.translate(JSON.stringify({
    type: 'result', uuid: 'result-1', total_cost_usd: 0.025,
    usage: { input_tokens: 20, cache_read_input_tokens: 30, cache_creation_input_tokens: 5, output_tokens: 7 },
  })), [{ type: 'usage', usage_id: 'result-1', input_tokens: 55,
    cached_input_tokens: 30, output_tokens: 7, cost_usd: 0.025, source: 'provider_reported' }]);
});

test('malformed provider usage is refused instead of converted into zero', () => {
  for (const usage of [{ input_tokens: -1, output_tokens: 2 }, { input_tokens: 1 },
    { input_tokens: 1.5, output_tokens: 2 }, { input_tokens: 1, output_tokens: 2, cached_input_tokens: 3 }]) {
    assert.throws(() => codexAdapter.translate(JSON.stringify({ type: 'turn.completed', usage })), /usage/i);
  }
});
