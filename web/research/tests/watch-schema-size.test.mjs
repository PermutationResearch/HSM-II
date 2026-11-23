// present_watch is a core tool, so its definition rides in every prompt (review, 2026-11-12). It was 3,894 bytes, most
// of them a reference pattern repeated nine times and nested rules validateArguments never enforces; parseRef and
// words() check those when the card resolves. The definition the model reads stays under 3,000 bytes.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createWatchTool, resolveWatch } from '../core/json-runtime/watch-report.mjs';

test('the always-on watch definition stays small, and a malformed reference is still refused when the card resolves', () => {
  const t = createWatchTool(), size = JSON.stringify({ name: t.name, description: t.description, parameters: t.inputSchema }).length;
  assert.ok(size < 3000, `present_watch definition is ${size} bytes`);
  const read = () => ({ tool: 'get_series', payload: { last: 101.5 } });
  assert.throws(() => resolveWatch({ title: 'Watch', rows: [{ label: 'BTC', value: 'last|usd' }] }, read), /is not a reference/);
});
