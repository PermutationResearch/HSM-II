// A failure after the answer's durable finalization cannot send a second terminal result.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync, rmSync, writeFileSync, chmodSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {createTurnTraces} from '../../research/learning/turn-traces.mjs';

const home = mkdtempSync(join(tmpdir(), 'research-final-status-')), bin = join(home, 'codex');
writeFileSync(bin, `#!/usr/bin/env node
const readline=require('node:readline');
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));
 if(m.id===1)send({id:1,result:{}});else if(m.id===2)send({id:2,result:{thread:{id:'fixture'},model:'fixture-model'}});
 else if(m.id===3){send({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:'Nothing to report.',tool_calls:[]})}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}});
`); chmodSync(bin, 0o700);
const child = spawn(process.execPath, ['--import', new URL('./fixtures/research-post-final-preload.mjs', import.meta.url).href,
  process.env.RESEARCH_SERVER_SCRIPT || 'research/local-workspace-server.mjs'], {cwd: new URL('..', import.meta.url),
  env: {...process.env, RESEARCH_HOME: home, MARKET_DESK_HOME: home, MARKET_DESK_RESEARCH_STORE: join(home, 'fixture.sqlite'), RESEARCH_CODEX_BIN: bin, RESEARCH_FLOW_SCREENER: '0', IRONFLOW_HIP4_RESEARCH_DATASET: ''},
  stdio: ['ignore', 'pipe', 'pipe']});
child.stderr.resume(); let traces;
try {
  let url, output = '';
  for await (const chunk of child.stdout) {output += chunk; url = output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0]; if (url) break;}
  assert.ok(url, 'workspace started');
  const response = await fetch(url + 'ask', {method: 'POST', headers: {origin: new URL(url).origin, 'content-type': 'application/json'},
    body: JSON.stringify({thread_id: 'd132ca97-6baa-4a2c-a01b-dced2809b1b9', provider: 'codex', question: 'Explain source availability for this research turn.'}), signal: AbortSignal.timeout(30000)});
  const events = (await response.text()).trim().split('\n').map(JSON.parse);
  assert.equal(events.filter(e => e.type === 'answer').length, 1);
  assert.equal(events.filter(e => e.type === 'error').length, 0, 'a saved answer cannot become a failed turn because later bookkeeping threw');
  assert.equal(events.filter(e => e.type === 'done').length, 1);
  assert.ok(events.some(e => e.type === 'step' && /saved/i.test(e.text)), 'the nonterminal follow-up failure is still visible');
  traces = createTurnTraces({home});
  const saved = traces.get(events.find(e => e.type === 'trace').id);
  assert.equal(saved.outcome, 'answered'); assert.equal(saved.lifecycle.state, 'finished');
  console.log('one saved answer and one completion, with a visible follow-up warning and no contradictory terminal error');
} finally {
  traces?.close(); child.kill('SIGTERM'); if (child.exitCode === null) await once(child, 'exit'); rmSync(home, {recursive: true, force: true});
}
