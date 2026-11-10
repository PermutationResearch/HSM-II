// Owner item 2 (2026-11-10): the frozen part of a step (preamble, instructions, tool map) comes first. The Claude CLI
// gets it as its system prompt with dynamic sections excluded (the only layout it caches across processes, measured
// 2026-11-10); stdin carries the date, tools and changing messages. Tested with a fake CLI that records what it got.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, chmod, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { claudeStreamingModelCall } from '../core/streaming-models.mjs';

test('Claude gets the frozen messages as its cached system prompt and only the moving part on stdin', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'prefix-')); t.after(() => rm(dir, { recursive: true, force: true }));
  const bin = join(dir, 'claude'), log = join(dir, 'seen.json');
  await writeFile(bin, `#!/usr/bin/env node
let input='';process.stdin.on('data',c=>input+=c);process.stdin.on('end',()=>{require('fs').writeFileSync(${JSON.stringify(log)},JSON.stringify({argv:process.argv.slice(2),input}));console.log(JSON.stringify({type:'result',structured_output:{content:'ok',tool_calls:[]},usage:{input_tokens:1,output_tokens:1}}))});
`);
  await chmod(bin, 0o755);
  const messages = [{ role: 'system', frozen: true, content: 'FROZEN-INSTRUCTIONS' }, { role: 'system', frozen: true, content: 'FROZEN-MAP' }, { role: 'system', content: 'MEMORY-HEADER' }, { role: 'user', content: 'What is BTC funding?' }];
  await claudeStreamingModelCall({ messages, tools: [{ name: 'get_funding' }] }, { command: bin, onDelta() {}, onUsage() {} });
  const { argv, input } = JSON.parse(await readFile(log, 'utf8'));
  assert.ok(argv.includes('--exclude-dynamic-system-prompt-sections'), 'dynamic sections excluded so the prefix caches');
  const system = argv[argv.indexOf('--append-system-prompt') + 1];
  assert.match(system, /^You are choosing the next step[\s\S]*FROZEN-INSTRUCTIONS\n\nFROZEN-MAP$/);
  assert.ok(!input.includes('FROZEN-'), 'frozen text is not resent on stdin');
  assert.match(input, /^Today is \d{4}-\d{2}-\d{2} \(UTC\)\.\n\n\{"tools":\[\{"name":"get_funding"\}\],"messages":\[\{"role":"system","content":"MEMORY-HEADER"\}/);
});

test('the turn loop marks exactly its instructions and tool map as frozen; memory and the question move', async () => {
  const { runAgentTurn } = await import('../core/local-research-agent.mjs');
  let first = null;
  await runAgentTurn({ question: 'What is BTC funding?', tools: [], emit: () => {}, memoryContext: 'Desk state: nothing tracked.', modelCall: async input => { first ??= input.messages; return { content: 'ok' }; } });
  const frozen = first.filter(m => m.frozen);
  assert.equal(frozen.length, 2);
  assert.match(frozen[0].content, /^You are a research assistant/);
  assert.match(frozen[1].content, /^Tool map\./);
  assert.ok(first.filter(m => !m.frozen).some(m => /Desk state: nothing tracked/.test(m.content)), 'memory is not frozen');
});
