// The chat client is one script, so two top-level functions with one name do not fail: the later one silently replaces
// the earlier everywhere. On 2026-11-09 a new options openInterestCard replaced the perp open interest card this way and
// every test still passed. Each top-level function name is declared once.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

test('each top-level function in the chat client is declared once', () => {
  const text = readFileSync(new URL('../ui/chat-workspace.js', import.meta.url), 'utf8');
  const names = [...text.matchAll(/^(?:async\s+)?function\s*\*?\s*([A-Za-z0-9_$]+)\s*\(/gm)].map(m => m[1]);
  assert.ok(names.length > 100, `found ${names.length} top-level functions; the pattern no longer matches the file`);
  const seen = new Set(), twice = names.filter(n => (seen.has(n) ? true : (seen.add(n), false)));
  assert.deepEqual(twice, [], 'declared more than once');
});
