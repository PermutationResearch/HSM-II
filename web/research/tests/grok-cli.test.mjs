// Grok on the person's own plan, through the official grok app (owner, 2026-11-22). A stand-in for the app prints the
// Messages stream its headless docs describe (streaming-messages-json); the real app is never run here.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, chmod, readFile, rm } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { grokStreamingModelCall } from '../models/streaming-models.mjs';

const dir = await mkdtemp(join(tmpdir(), 'grok-cli-test-'));
test.after(() => rm(dir, { recursive: true, force: true }));
const seenFile = join(dir, 'seen.json');
// The stand-in records what it was started with, then answers as the app does: an init line, a message whose text is
// the JSON answer in two deltas, and a result carrying the structured output and the usage buckets.
async function standIn(name, body) {
  const bin = join(dir, name);
  await writeFile(bin, `#!/usr/bin/env node
const fs=require('node:fs'),argv=process.argv.slice(2),file=argv[argv.indexOf('--prompt-file')+1];
fs.writeFileSync(${JSON.stringify(seenFile)},JSON.stringify({argv,file,prompt:fs.readFileSync(file,'utf8'),key:process.env.XAI_API_KEY??null,memory:process.env.GROK_MEMORY??null}));
const out=v=>console.log(JSON.stringify(v));
${body}
`);
  await chmod(bin, 0o755);
  return bin;
}

test('Grok answers from its plan: prompt in a removed private file, no tools, no key, streamed text and usage', async () => {
  const bin = await standIn('grok', `const answer=JSON.stringify({content:'BTC funding is positive',tool_calls:[]});
out({type:'system',subtype:'init',model:'grok-4.6',tools:[]});
out({type:'stream_event',event:{type:'message_start',message:{model:'grok-4.6',usage:{input_tokens:100,cache_read_input_tokens:900,cache_creation_input_tokens:0,output_tokens:0}}}});
for(const text of [answer.slice(0,12),answer.slice(12)])out({type:'stream_event',event:{type:'content_block_delta',index:0,delta:{type:'text_delta',text}}});
out({type:'result',subtype:'success',is_error:false,result:answer,structured_output:JSON.parse(answer),usage:{input_tokens:100,cache_read_input_tokens:900,cache_creation_input_tokens:0,output_tokens:40}});`);
  const deltas = [], usage = [];
  process.env.XAI_API_KEY = 'xai-not-for-the-plan';
  try {
    const reply = await grokStreamingModelCall({ messages: [{ role: 'user', content: 'SOL funding?' }], tools: [{ name: 'perp_funding' }] }, { command: bin, onDelta: d => deltas.push(d), onUsage: u => usage.push(u) });
    assert.deepEqual(reply, { role: 'assistant', content: 'BTC funding is positive', tool_calls: [] });
  } finally { delete process.env.XAI_API_KEY; }
  const seen = JSON.parse(await readFile(seenFile, 'utf8'));
  assert.match(seen.prompt, /SOL funding\?/, 'the prompt reaches the app through its prompt file');
  assert.equal(existsSync(seen.file), false, 'the prompt file is removed when the call ends');
  assert.equal(seen.argv[seen.argv.indexOf('--tools') + 1], '', 'no built-in tools');
  for (const flag of ['--disable-web-search', '--no-subagents', '--no-plan']) assert.ok(seen.argv.includes(flag), `${flag} is passed`);
  assert.equal(seen.argv[seen.argv.indexOf('--output-format') + 1], 'streaming-messages-json');
  assert.equal(seen.key, null, 'an xAI API key is not handed to the plan app');
  assert.equal(seen.memory, '0', 'desk turns stay out of Grok\'s cross-session memory');
  assert.equal(deltas.join(''), JSON.stringify({ content: 'BTC funding is positive', tool_calls: [] }), 'the streamed text is the reply');
  assert.deepEqual(usage.map(u => [u.provider, u.model, u.input_tokens, u.cached_input_tokens, u.output_tokens]), [['grok-cli', 'grok-4.6', 1000, 900, 40]]);
});

test('a failed Grok turn says why, in the app\'s own words', async () => {
  const bin = await standIn('grok-signed-out', `out({type:'result',subtype:'error_during_execution',is_error:true,usage:{input_tokens:0,output_tokens:0},errors:['Not signed in. To authenticate without a browser, run:\\n  grok login --device-code']});process.exit(1);`);
  await assert.rejects(grokStreamingModelCall({ messages: [], tools: [] }, { command: bin }), /^Error: Grok request failed: Not signed in\. To authenticate without a browser, run:$/);
  assert.equal(existsSync(JSON.parse(await readFile(seenFile, 'utf8')).file), false, 'the prompt file is removed after a failure too');
});

test('a picture is refused before the app starts', async () => {
  await assert.rejects(grokStreamingModelCall({ messages: [], tools: [], images: [{ media_type: 'image/png', data: 'AA==' }] }, { command: join(dir, 'missing') }), /Grok here does not read pictures yet/);
});
