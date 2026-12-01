// Research chat's Codex turns must not start the MCP servers in the user's Codex config. Each one is a separate
// program (one booted a full Postgres + auth + PostgREST copy per turn), which costs memory and latency.
import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, writeFile, chmod, readFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {codexStreamingModelCall} from '../models/streaming-models.mjs';

// Behaves like `codex app-server` 0.163 as probed on 2026-11-17: thread/start launches every server defined in the
// config unless the thread's config sets it `enabled: false`, and disabling a name that is not defined fails the thread.
async function fakeCodex(dir, defined) {
  const bin = join(dir, 'codex'), started = join(dir, 'started');
  await writeFile(bin, `#!/usr/bin/env node
const fs=require('fs');const defined=${JSON.stringify(defined)};const out=x=>console.log(JSON.stringify(x));let buf='';
process.stdin.on('data',c=>{buf+=c;let i;while((i=buf.indexOf('\\n'))>=0){const m=JSON.parse(buf.slice(0,i));buf=buf.slice(i+1);
if(m.id===1)out({id:1,result:{}});
if(m.id===2){const off=m.params.config?.mcp_servers||{};const unknown=Object.keys(off).find(n=>!defined.includes(n));
 if(unknown){out({id:2,error:{message:'invalid transport in mcp_servers.'+unknown}});continue}
 for(const n of defined)if(off[n]?.enabled!==false)fs.appendFileSync(${JSON.stringify(started)},n+'\\n');out({id:2,result:{thread:{id:'t'}}})}
if(m.id===3){out({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:'ok',tool_calls:[]})}});out({method:'turn/completed',params:{turn:{status:'completed'}}})}}});
`);
  await chmod(bin, 0o755);
  return {bin, started: () => readFile(started, 'utf8').then(s => s.split('\n').filter(Boolean), () => [])};
}

test('a Codex turn starts none of the MCP servers in the user config', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'research-codex-mcp-'));
  try {
    await writeFile(join(dir, 'config.toml'), [
      'model = "gpt-5"', '# [mcp_servers.retired]', '[mcp_servers.plain]', 'command = "node"', '[mcp_servers.plain.env]', 'A = "1"',
      '[mcp_servers."dotted.name"]', 'url = "http://127.0.0.1:1/mcp"', ''].join('\n'));
    const codex = await fakeCodex(dir, ['plain', 'dotted.name']);
    const reply = await codexStreamingModelCall({messages: [], tools: []}, {command: codex.bin, codexHome: dir});
    assert.equal(reply.content, 'ok');
    assert.deepEqual(await codex.started(), [], 'user MCP servers were started by a research turn');
  } finally { await rm(dir, {recursive: true, force: true}); }
});

test('a Codex home without a config still runs the turn', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'research-codex-mcp-'));
  try {
    const codex = await fakeCodex(dir, []);
    assert.equal((await codexStreamingModelCall({messages: [], tools: []}, {command: codex.bin, codexHome: dir})).content, 'ok');
  } finally { await rm(dir, {recursive: true, force: true}); }
});
