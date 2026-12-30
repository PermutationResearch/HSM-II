#!/usr/bin/env node
// Developer onboarding for read-only collector adapters. No provider calls during new/check/enable.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve, join } from 'node:path';
import { pathToFileURL, fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import { readManifests, buildSourceIndex } from './build-source-index.mjs';
import { GROUPS } from '../core/tool-map.mjs';

const ROOT = fileURLToPath(new URL('../sources/',import.meta.url));
const validId = id => typeof id === 'string' && /^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/.test(id);
const fail = message => { throw Error(message); };
export async function checkSource(id, {dir = ROOT, runTests = true} = {}) {
  if (!validId(id)) fail('Use a lowercase source id, such as meteora or my-provider');
  const manifests = readManifests(dir), m = manifests.find(m => m.id === id);
  if (!m?.factory) fail(`${id}: add an exported tool factory to the manifest`);
  const factory = (await import(pathToFileURL(join(dir,id,m.module)).href))[m.factory];
  if (typeof factory !== 'function') fail(`${id}: missing exported factory ${m.factory}`);
  const tools = factory({fetchImpl:()=>fail('Factories must not fetch before a tool is called')});
  if (!Array.isArray(tools) || !tools.length) fail(`${id}: factory must synchronously return tools`);
  const names = tools.map(t=>t.name).sort(), expected = m.tools.map(t=>t.name).sort();
  if (new Set(names).size !== names.length || JSON.stringify(names) !== JSON.stringify(expected)) fail(`${id}: factory tools must exactly match the manifest`);
  const groups = new Set(GROUPS.map(g=>g.id));
  for (const t of m.tools) {
    if (!groups.has(t.group) || !t.label) fail(`${id}: ${t.name} needs an existing group and a progress label`);
    if (manifests.some(other=>other.id !== id && other.tools.some(x=>x.name === t.name))) fail(`${id}: duplicate tool name ${t.name}`);
  }
  for (const t of tools) if (!t.description || t.inputSchema?.type !== 'object' || t.inputSchema.additionalProperties !== false || t.annotations?.readOnlyHint !== true || t.annotations?.openWorldHint !== true || typeof t.handler !== 'function') fail(`${id}: ${t.name} needs a bounded object schema, description, handler and read-only public-source annotations`);
  const test = join(dir,id,'contract.test.mjs');
  if (!existsSync(test)) fail(`${id}: contract.test.mjs is required (success, malformed data, missing values and failures)`);
  if (runTests) {
    const env = {...process.env}; delete env.NODE_TEST_CONTEXT;
    // Keep the inherited CI reporter active. Node requires one destination
    // per reporter, and only the TAP stream belongs on the parser's stdout.
    const reporters = ['--test-reporter=tap'];
    if (/(?:^|\s)--test-reporter(?:=|\s)/.test(env.NODE_OPTIONS ?? '')) {
      if (!/(?:^|\s)--test-reporter-destination(?:=|\s)/.test(env.NODE_OPTIONS))
        reporters.push('--test-reporter-destination=stderr');
      reporters.push('--test-reporter-destination=stdout');
    }
    const result = spawnSync(process.execPath,['--test',...reporters,test],{env,encoding:'utf8',maxBuffer:2*1024*1024});
    process.stdout.write(result.stdout ?? ''); process.stderr.write(result.stderr ?? '');
    if (result.status !== 0 || !/^# tests [1-9][0-9]*$/m.test(result.stdout ?? '') || !/^# pass [1-9][0-9]*$/m.test(result.stdout ?? '')) fail(`${id}: adapter tests failed; source stays unchanged`);
  }
  return {id, enabled:m.enabled !== false, tools:names, tests:test};
}

export function newSource(id, {dir = ROOT, provider, group = 'onchain'} = {}) {
  if (!validId(id)) fail('Use a lowercase source id, such as meteora or my-provider');
  if (!GROUPS.some(g=>g.id === group)) fail('Choose an existing tool-map group');
  const url = new URL(provider); if (url.protocol !== 'https:' || url.username || url.password) fail('provider must be an HTTPS origin without credentials');
  const folder = join(dir,id); if (existsSync(folder)) fail(`${id} already exists; nothing overwritten`);
  const name = `get_${id.replaceAll('-','_')}_data`;
  mkdirSync(folder,{recursive:true});
  writeFileSync(join(folder,'manifest.json'),JSON.stringify({schema:'research-source/v1',id,title:id,module:`./${id}.mjs`,factory:'createTools',enabled:false,provider:url.origin,auth:'none',tools:[{name,group,label:`Reading ${id}`}],feeds:[],limits:'Document timeout, response cap, pagination and provider limits before enabling.',terms:''},null,2)+'\n');
  writeFileSync(join(folder,`${id}.mjs`),`// Draft collector. Use Node built-ins only; normalize units and retain source timing.\nexport function createTools({fetchImpl = fetch} = {}) {\n  return [{name:${JSON.stringify(name)}, description:'Replace with the exact public read, coverage and limitations.', inputSchema:{type:'object',properties:{},required:[],additionalProperties:false}, annotations:{readOnlyHint:true,openWorldHint:true}, handler:async()=>{void fetchImpl; throw Error('Implement this collector before enabling');}}];\n}\n`);
  writeFileSync(join(folder,'contract.test.mjs'),`import test from 'node:test';\nimport assert from 'node:assert/strict';\n// Replace this failure with fixture-backed tests; no network or credentials.\ntest('adapter is implemented and normalized',()=>assert.fail('Add success, missing-value, malformed-response and transport tests'));\n`);
  return folder;
}

export async function main(args = process.argv.slice(2)) {
  const [command,id,...rest] = args;
  const option = flag => rest[rest.indexOf(flag)+1];
  if (command === 'new') { const folder = newSource(id,{provider:option('--provider'),group:rest.includes('--group')?option('--group'):'onchain'}); console.log(`Created disabled draft: ${folder}\nImplement reader and contract tests, then run check and enable.`); return; }
  if (command === 'check' || command === 'enable') {
    const result = await checkSource(id);
    if (command === 'enable') { const path = join(ROOT,id,'manifest.json'), m = JSON.parse(readFileSync(path)); m.enabled = true; writeFileSync(path,JSON.stringify(m,null,2)+'\n'); buildSourceIndex(); result.enabled = true; }
    console.log(JSON.stringify(result,null,2)); return;
  }
  if (command === 'list') { console.table(readManifests().map(m=>({id:m.id,mode:m.enabled === false ? 'draft' : m.factory ? 'automatic' : 'legacy',auth:m.auth,tools:m.tools.length}))); return; }
  console.log('Source onboarding:\n  node web/research/scripts/source.mjs new <id> --provider https://api.example.com [--group onchain]\n  node web/research/scripts/source.mjs check <id>\n  node web/research/scripts/source.mjs enable <id>\n  node web/research/scripts/source.mjs list');
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main().catch(error=>{console.error(error.message);process.exitCode=1});
