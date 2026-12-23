// What the model is offered on a fresh install against the owner's desk, through the real workspace server and a
// fixture model CLI that keeps what it was sent (desk-defaults.mjs, 2026-11-18). The tools that run the learning loop
// reach a chat only on the owner's desk; reading policy versions stays for everyone.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const SERVER = process.env.RESEARCH_SERVER_SCRIPT || new URL('../research/local-workspace-server.mjs', import.meta.url).pathname;

async function offered(extraEnv) {
  const dir = mkdtempSync(join(tmpdir(), 'research-defaults-')), bin = join(dir, 'codex'), sent = join(dir, 'sent.jsonl');
  // The model sees a group's tools only once it has loaded the group, so the fixture's first step loads "desk" and
  // its second answers; the second request is the one that lists the desk tools.
  writeFileSync(bin, `#!/usr/bin/env node
const readline=require('readline'),fs=require('fs');
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));if(m.id===1)send({id:1,result:{}});else if(m.id===2)send({id:2,result:{thread:{id:'fixture'},model:'fixture-model'}});else if(m.id===3){fs.appendFileSync(${JSON.stringify(sent)},line+'\\n');const first=fs.readFileSync(${JSON.stringify(sent)},'utf8').trim().split('\\n').length===1;send({method:'item/agentMessage/delta',params:{delta:JSON.stringify(first?{content:'',tool_calls:[{name:'load_tools',arguments_json:JSON.stringify({groups:['desk'],why:'policy tools'})}]}:{content:'Nothing to report.',tool_calls:[]})}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}});
`); chmodSync(bin, 0o700);
  const env = { ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, MARKET_DESK_RESEARCH_STORE: join(dir, 'fixture.sqlite'), RESEARCH_CODEX_BIN: bin, RESEARCH_WORKSPACE_PORT: '0', IRONFLOW_HIP4_RESEARCH_DATASET: '', ...extraEnv };
  for (const name of ['RESEARCH_OWNER_DESK', 'RESEARCH_LEARNING_TOOLS']) if (!(name in extraEnv)) delete env[name];
  const child = spawn(process.execPath, [SERVER], { cwd: new URL('..', import.meta.url), env, stdio: ['ignore', 'pipe', 'pipe'] });
  try {
    let url, output = ''; for await (const chunk of child.stdout) { output += chunk; url = output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0]; if (url) break; } assert.ok(url, 'fixture: the server started');
    const response = await fetch(url + 'ask', { method: 'POST', headers: { origin: new URL(url).origin, 'content-type': 'application/json' }, body: JSON.stringify({ thread_id: '5b0c6e0e-1d1c-4c58-9f0f-0b6d7f3a2c11', provider: 'codex', question: 'Which version of the desk policy is in force, and can you improve how the desk routes questions?' }) }), body = await response.text();
    assert.equal(response.status, 200, body.slice(0, 200));
    assert.ok(body.trim().split('\n').map(JSON.parse).some(e => e.type === 'done'), 'fixture: the turn ran to its end');
    const steps = readFileSync(sent, 'utf8').trim().split('\n');
    assert.ok(steps.length >= 2, 'fixture: the model was asked again after loading the desk group');
    return steps[1];
  } finally { child.kill('SIGTERM'); if (child.exitCode === null) await once(child, 'exit'); rmSync(dir, { recursive: true, force: true }); }
}

test('a fresh install offers the chat no tool that runs the learning loop', async () => {
  const sent = await offered({});
  assert.equal(sent.includes('policy_versions'), true, 'fixture: the model was sent the desk tools, and reading versions stays');
  for (const name of ['improve_policy', 'rollback_policy', 'run_policy_report', 'policy_report', 'dream_now']) assert.equal(sent.includes(name), false, `${name} is not offered`);
});

test('the owner\'s desk offers them as before', async () => {
  const sent = await offered({ RESEARCH_OWNER_DESK: '1' });
  for (const name of ['policy_versions', 'improve_policy', 'rollback_policy', 'run_policy_report', 'dream_now']) assert.equal(sent.includes(name), true, `${name} is offered`);
});
