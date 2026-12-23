// Reproducible measurement (owner item 7, 2026-11-10): every turn trace and routing-eval report names the code it
// measured. Tested through codeVersion, createTurnTraces and the routing eval's scoring with a fake provider.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { codeVersion } from '../learning/code-version.mjs';
import { createTurnTraces } from '../learning/turn-traces.mjs';
import { routeOnce, scoreRouting } from '../eval/routing-eval.mjs';

const temp = t => { const d = mkdtempSync(join(tmpdir(), 'code-version-')); t.after(() => rmSync(d, { recursive: true, force: true })); return d; };

test('the code fingerprint changes with any runtime file and nothing else; outside git it says so', t => {
  const root = temp(t);
  mkdirSync(join(root, 'core'), { recursive: true }); mkdirSync(join(root, 'core', 'node_modules'), { recursive: true });
  writeFileSync(join(root, 'core', 'a.mjs'), 'export const a = 1;\n');
  const first = codeVersion(root, ['core']);
  assert.deepEqual([first.files, first.git_head, first.dirty], [1, null, null]);
  writeFileSync(join(root, 'core', 'node_modules', 'dep.js'), 'ignored');
  writeFileSync(join(root, 'notes.md'), 'outside the code dirs');
  assert.equal(codeVersion(root, ['core']).tree_sha256, first.tree_sha256, 'node_modules and files outside the code dirs do not count');
  writeFileSync(join(root, 'core', 'a.mjs'), 'export const a = 2;\n');
  assert.notEqual(codeVersion(root, ['core']).tree_sha256, first.tree_sha256, 'one changed byte changes it');
  assert.match(codeVersion().tree_sha256, /^[0-9a-f]{64}$/, 'the real package hashes');
});

test('every turn trace records the code that ran it', t => {
  const home = temp(t), code = { tree_sha256: 'f'.repeat(64), files: 170, git_head: 'abc', dirty: false };
  const traces = createTurnTraces({ home, code });
  t.after(() => traces.close?.());
  const trace = traces.begin({ threadId: 'th', question: 'BTC funding?' });
  trace.end?.({ answer: 'ok' });
  const row = (traces.list?.({ limit: 1 }) ?? traces.recent?.({ limit: 1 }) ?? [])[0] ?? traces.get?.(trace.id);
  assert.deepEqual(row?.code, code);
});

test('the routing eval counts provider tokens per case and input tokens per correctly routed case', async () => {
  const tools = [{ name: 'get_funding', description: 'Funding.', inputSchema: { type: 'object', properties: {} }, handler: () => ({}) }];
  const modelCall = async (input, options) => { options.onUsage?.({ input_tokens: 1000, cached_input_tokens: 600, cache_write_input_tokens: 300, output_tokens: 20 }); return { role: 'assistant', content: '', tool_calls: [{ function: { name: 'get_funding', arguments: '{}' } }] }; };
  const r = await routeOnce({ question: 'What is BTC funding?', tools, modelCall });
  assert.deepEqual(r.tokens, { calls: 1, input: 1000, cached: 600, cache_write: 300, output: 20 });
  const report = scoreRouting([{ id: 'a', question: 'q', tools: ['get_funding'], groups: [] }, { id: 'b', question: 'q', tools: ['other'], groups: [] }], [r, r]);
  assert.deepEqual(report.tokens, { input: 2000, cached: 1200, cache_write: 600, output: 40, input_per_correct_tool: 2000 }, 'two cases spent 2,000 input tokens for one correct route');
});
