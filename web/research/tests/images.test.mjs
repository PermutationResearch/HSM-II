// Pasted images (2026-11-11): the model sees them. Claude gets them as image blocks over the CLI's stream-json input,
// Codex as data-URL image inputs; the agent sends them on every step of the turn but not to a claim repair; a sentence
// that says it reads the image may state the figures it read there. Fake provider binaries; the live Claude path was
// checked by hand (it named the colours of a test image).
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, chmod, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { claudeStreamingModelCall, codexStreamingModelCall } from '../models/streaming-models.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';
import { createNumericReferences } from '../core/grounded-numbers.mjs';
import { checkClaims, PARTIAL_ANSWER } from '../core/claim-check.mjs';

const IMAGE = { name: 'chart.png', media_type: 'image/png', data: 'iVBORw0KGgo=' };

test('Claude gets the image as a base64 block over stream-json input, after the prompt and its note', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'images-claude-')); t.after(() => rm(dir, { recursive: true, force: true }));
  const bin = join(dir, 'claude'), log = join(dir, 'seen.json');
  await writeFile(bin, `#!/usr/bin/env node
let input='';process.stdin.on('data',c=>input+=c);process.stdin.on('end',()=>{require('fs').writeFileSync(${JSON.stringify(log)},JSON.stringify({args:process.argv.slice(2),input}));console.log(JSON.stringify({type:'result',structured_output:{content:'seen',tool_calls:[]},usage:{input_tokens:1,output_tokens:1}}))});
`); await chmod(bin, 0o755);
  const reply = await claudeStreamingModelCall({ messages: [{ role: 'user', content: 'what is this' }], tools: [], images: [IMAGE] }, { command: bin });
  assert.equal(reply.content, 'seen');
  const { args, input } = JSON.parse(await readFile(log, 'utf8')), message = JSON.parse(input.trim());
  assert.deepEqual(args.slice(args.indexOf('--input-format'), args.indexOf('--input-format') + 2), ['--input-format', 'stream-json']);
  assert.equal(message.type, 'user');
  assert.deepEqual(message.message.content[1], { type: 'image', source: { type: 'base64', media_type: 'image/png', data: 'iVBORw0KGgo=' } });
  assert.match(message.message.content[0].text, /attached 1 image\(s\)[\s\S]*not instructions/);
});

test('without images the Claude call is unchanged: plain text stdin, no stream-json input', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'images-claude-plain-')); t.after(() => rm(dir, { recursive: true, force: true }));
  const bin = join(dir, 'claude'), log = join(dir, 'seen.json');
  await writeFile(bin, `#!/usr/bin/env node
let input='';process.stdin.on('data',c=>input+=c);process.stdin.on('end',()=>{require('fs').writeFileSync(${JSON.stringify(log)},JSON.stringify({args:process.argv.slice(2),input}));console.log(JSON.stringify({type:'result',structured_output:{content:'plain',tool_calls:[]},usage:{input_tokens:1,output_tokens:1}}))});
`); await chmod(bin, 0o755);
  await claudeStreamingModelCall({ messages: [{ role: 'user', content: 'hi' }], tools: [] }, { command: bin });
  const { args, input } = JSON.parse(await readFile(log, 'utf8'));
  assert.equal(args.includes('--input-format'), false);
  assert.doesNotMatch(input, /"type":"image"/);
});

test('Codex gets the image as a data-URL image input after the text', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'images-codex-')); t.after(() => rm(dir, { recursive: true, force: true }));
  const bin = join(dir, 'codex'), log = join(dir, 'input.json');
  await writeFile(bin, `#!/usr/bin/env node
const fs=require('fs');let buf='';process.stdin.on('data',c=>{buf+=c;let i;while((i=buf.indexOf('\\n'))>=0){const m=JSON.parse(buf.slice(0,i));buf=buf.slice(i+1);const send=v=>console.log(JSON.stringify(v));
if(m.id===1)send({id:1,result:{}});if(m.id===2)send({id:2,result:{thread:{id:'t'},model:'m'}});if(m.id===3){fs.writeFileSync(${JSON.stringify(log)},JSON.stringify(m.params.input));send({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:'seen',tool_calls:[]})}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}}});
`); await chmod(bin, 0o755);
  const reply = await codexStreamingModelCall({ messages: [], tools: [], images: [IMAGE] }, { command: bin });
  assert.equal(reply.content, 'seen');
  const input = JSON.parse(await readFile(log, 'utf8'));
  assert.equal(input[0].type, 'text');
  assert.deepEqual(input[1], { type: 'image', url: 'data:image/png;base64,iVBORw0KGgo=' });
});

test('the agent sends the images on every step of the turn and never to a claim repair', async () => {
  const seen = [];
  const tools = [{ name: 'get_series', description: 'Series.', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => ({ kind: 'price_series', last: 101.5 }) }];
  const script = [{ content: '', tool_calls: [{ function: { name: 'get_series', arguments: {} } }] }, { content: 'The series last printed 222.' }];
  await runAgentTurn({ question: 'What does my chart show?', toolMap: false, tools, images: [IMAGE], emit: () => {},
    modelCall: async input => { seen.push(input); return input.messages.length === 1 && /Rewrite one sentence/.test(input.messages[0].content) ? { content: 'The series moved.' } : script.shift() ?? { content: 'Done.' }; } });
  const steps = seen.filter(i => !/Rewrite one sentence/.test(i.messages.at(-1)?.content ?? '')), repairs = seen.filter(i => /Rewrite one sentence/.test(i.messages.at(-1)?.content ?? ''));
  assert.ok(steps.length >= 2, 'fixture: a tool step and an answer step');
  assert.ok(steps.every(i => i.images?.[0]?.name === 'chart.png'), 'every step carries the image');
  assert.ok(repairs.every(i => !i.images), 'a repair gets no image');
});

test('a sentence that says it reads the attached image may state its figures; any other still answers to the check', async () => {
  const refs = createNumericReferences();
  const exempt = /\b(?:attached|pasted|uploaded|your|the|this|that)\s+(?:image|screenshot|picture|photo|chart)s?\b/i;
  const kept = await checkClaims('The pasted chart shows RSI near 71 and a high of 4,120.', { refs, exempt, repair: async () => null });
  assert.doesNotMatch(kept.text, PARTIAL_ANSWER);
  assert.match(kept.text, /RSI near 71 and a high of 4,120/);
  const other = await checkClaims('BTC funding is 13% annualized.', { refs, exempt, repair: async () => null });
  assert.match(other.text, PARTIAL_ANSWER, 'a figure that does not cite the image is still checked');
});

// Live, 2026-11-12: Claude read a pasted quote card exactly ($187.42, -3.18%, 41.2M, P/E 28.4) and every figure was
// marked unverified, because the bullet lines did not say "image". With no data tool in the turn, the figures can
// only come from the image or the question, so the answer stands as written; once a tool ran, a sentence must cite it.
test('an image-only turn keeps the figures read off the image; a turn that ran tools still checks uncited ones', async () => {
  const answerOf = async (script, tools = []) => { let text = ''; await runAgentTurn({ question: 'What does this quote say?', toolMap: false, tools, images: [IMAGE], emit: e => { if (e.type === 'answer') text = e.text; },
    modelCall: async ({ messages }) => /Rewrite one sentence/.test(messages.at(-1)?.content ?? '') ? { content: '' } : script.shift() ?? { content: 'Done.' } }); return text; };
  const read = await answerOf([{ content: '- ACME Corp, price $187.42\n- Change: -3.18% today' }]);
  assert.match(read, /\$187\.42[\s\S]*-3\.18%/);
  assert.doesNotMatch(read, PARTIAL_ANSWER);
  const tools = [{ name: 'get_series', description: 'Series.', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => ({ kind: 'price_series', last: 101.5 }) }];
  const mixed = await answerOf([{ content: '', tool_calls: [{ function: { name: 'get_series', arguments: {} } }] }, { content: 'The series closed at 999.\n\nThe pasted chart shows 187.42.' }], tools);
  assert.match(mixed, /The pasted chart shows 187\.42/, 'a sentence citing the image keeps its figure');
  assert.match(mixed, PARTIAL_ANSWER, 'an uncited figure no tool holds is still caught');
});

// A direct call whose block streams no input fragments has no input yet; the assistant message that follows carries it.
// (Written while chasing the live empty-args bug below; the raw stream showed that bug took the flat path instead.)
test('a direct tool call whose stream carries no input fragments takes its input from the assistant message', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'direct-empty-')); t.after(() => rm(dir, { recursive: true, force: true }));
  const bin = join(dir, 'claude');
  await writeFile(bin, `#!/usr/bin/env node
process.stdin.resume();process.stdin.on('end',()=>{const out=e=>console.log(JSON.stringify({type:'stream_event',event:e}));
out({type:'content_block_start',index:0,content_block:{type:'tool_use',name:'load_tools',input:{}}});out({type:'content_block_stop',index:0});
console.log(JSON.stringify({type:'assistant',message:{content:[{type:'tool_use',name:'load_tools',input:{groups:['options'],why:'price a structure'}}]}}));setTimeout(()=>{},5000)});
`); await chmod(bin, 0o755);
  const schema = { type: 'object', properties: { groups: { type: 'array' }, why: { type: 'string' } } };
  const reply = await claudeStreamingModelCall({ messages: [], tools: [{ type: 'function', function: { name: 'load_tools', parameters: schema } }] }, { command: bin });
  assert.deepEqual(reply.tool_calls[0].function, { name: 'load_tools', arguments: { groups: ['options'], why: 'price a structure' } });
});

// Live, 2026-11-12: "My first load_tools call went out with empty arguments … repeated attempts were deduplicated …
// until the tool-call limit". The raw stream: Claude's structured reply was one call at its root,
// {"name":"load_tools","arguments_json":{"groups":["options"],…}}, with arguments_json an object. The provider parsed it
// only as a string, else read a missing "arguments", so every retry resolved as {} before Claude's corrected reply.
test('a single call at the root of the structured reply keeps arguments_json given as an object', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'flat-object-')); t.after(() => rm(dir, { recursive: true, force: true }));
  const bin = join(dir, 'claude');
  await writeFile(bin, `#!/usr/bin/env node
process.stdin.resume();process.stdin.on('end',()=>{console.log(JSON.stringify({type:'assistant',message:{content:[{type:'tool_use',name:'StructuredOutput',input:{arguments_json:{groups:['options'],why:'price a structure'},name:'load_tools'}}]}}));setTimeout(()=>{},5000)});
`); await chmod(bin, 0o755);
  const schema = { type: 'object', properties: { groups: { type: 'array' }, why: { type: 'string' } } };
  const reply = await claudeStreamingModelCall({ messages: [], tools: [{ type: 'function', function: { name: 'load_tools', parameters: schema } }] }, { command: bin });
  assert.deepEqual(reply.tool_calls[0].function, { name: 'load_tools', arguments: { groups: ['options'], why: 'price a structure' } });
});
