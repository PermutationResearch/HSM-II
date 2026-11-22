// Effort routing: the loader's effort tag sets how hard the model thinks on the following steps (mechanical low,
// standard medium, deep high), and each provider gets it in its own form.
import test from 'node:test';
import assert from 'node:assert/strict';
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { runAgentTurn } from '../core/local-research-agent.mjs';
import { codexStreamingModelCall, claudeStreamingModelCall } from '../models/streaming-models.mjs';
import { loadToolsDefinition } from '../core/tool-map.mjs';

const tool = name => ({ name, description: `${name}.`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => ({ kind: 'x', ok: true }) });
const load = (groups, effort) => ({ content: '', tool_calls: [{ function: { name: 'load_tools', arguments: { groups, why: 'w', ...(effort ? { effort } : {}) } } }] });
const call = name => ({ content: '', tool_calls: [{ function: { name, arguments: {} } }] });

test('the loader tag sets each later call: standard by default, mechanical for plumbing, deep for synthesis', async () => {
  const efforts = [], events = [];
  const script = [load(['perps'], 'mechanical'), call('get_funding'), load(['ideas'], 'deep'), call('market_pulse'), { content: 'Done.' }];
  let step = 0;
  await runAgentTurn({ question: 'Explain the market mood today', tools: [tool('get_funding'), tool('market_pulse')], emit: e => events.push(e), modelCall: async (input, options) => { efforts.push(options.effort); return script[step++]; } });
  // Once a tool result is in, a mechanical tag no longer lowers the level (2026-11-11: 28 of 110 turns answered at low).
  assert.deepEqual(efforts, ['medium', 'low', 'medium', 'high', 'high']);
  assert.deepEqual(events.filter(e => e.type === 'route' && e.path === 'map' && e.groups.length).map(e => e.effort), ['mechanical', 'deep']);
  const def = loadToolsDefinition(['get_funding']);
  assert.deepEqual(def.inputSchema.properties.effort.enum, ['mechanical', 'standard', 'deep']);
  assert.ok(!def.inputSchema.required.includes('effort'), 'the tag is optional');
});

test('an unknown tag leaves the level where it was', async () => {
  const efforts = [];
  const script = [load(['perps'], 'turbo'), call('get_funding'), { content: 'Done.' }];
  let step = 0;
  await runAgentTurn({ question: 'Explain the market mood today', tools: [tool('get_funding')], emit: () => {}, modelCall: async (input, options) => { efforts.push(options.effort); return script[step++]; } });
  // The middle step runs after groups are loaded and before any tool: it only picks a tool, so it runs light (brief §14,
  // 2026-11-08). The unknown tag still changes nothing: synthesis stays standard.
  assert.deepEqual(efforts, ['medium', 'low', 'medium']);
});

test('Codex gets model_reasoning_effort and Claude gets --effort; no flag without a level', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'effort-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const fake = name => { const p = join(dir, name); writeFileSync(p, `#!/bin/sh\nprintf '%s\\n' "$@" > "${p}.args"\nexit 3\n`); chmodSync(p, 0o755); return p; };
  const codex = fake('codex'), claude = fake('claude'), input = { messages: [{ role: 'user', content: 'q' }], tools: [] };
  await codexStreamingModelCall(input, { command: codex, effort: 'low' }).catch(() => {});
  assert.match(readFileSync(`${codex}.args`, 'utf8'), /^-c\nmodel_reasoning_effort="low"$/m);
  await claudeStreamingModelCall(input, { command: claude, effort: 'high' }).catch(() => {});
  assert.match(readFileSync(`${claude}.args`, 'utf8'), /^--effort\nhigh$/m);
  await claudeStreamingModelCall(input, { command: claude }).catch(() => {});
  assert.doesNotMatch(readFileSync(`${claude}.args`, 'utf8'), /--effort/);
});
