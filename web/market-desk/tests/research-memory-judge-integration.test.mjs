// A real workspace turn must use the relevance judge on a model-requested memory lookup too.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync, rmSync, writeFileSync, readFileSync, chmodSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {createEpisodes} from '../../research/learning/episodes.mjs';

const home = mkdtempSync(join(tmpdir(), 'research-memory-gate-')), bin = join(home, 'codex'), log = join(home, 'fixture-calls.jsonl');
const episodes = createEpisodes({home});
await episodes.record({threadId: 'old-conversation', question: 'BTC SAVED_EPISODE_SENTINEL', calls: [{name: 'get_funding', args: {symbol: 'BTC'}}], outcome: 'answered', handles: ['ev_a000000000000000']});
episodes.close();
writeFileSync(bin, `#!/usr/bin/env node
const fs=require('node:fs'),readline=require('node:readline');
readline.createInterface({input:process.stdin}).on('line',line=>{
 const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));
 if(m.id===1)send({id:1,result:{}});
 else if(m.id===2)send({id:2,result:{thread:{id:'fixture'},model:'fixture-model'}});
 else if(m.id===3){
  const text=m.params.input[0].text,data=JSON.parse(text.slice(text.lastIndexOf('\\n\\n')+2));
  const judging=data.messages[0]?.content.startsWith('You decide which earlier research runs');
  fs.appendFileSync(process.env.RECALL_FIXTURE_LOG,JSON.stringify({kind:judging?'judge':'agent'})+'\\n');
  let reply;
  if(judging)reply={content:JSON.stringify({admit:[],why:'fixture rejects all stored episodes'}),tool_calls:[]};
  else if(!data.tools.some(t=>t.function?.name==='asset_memory'))reply={content:'',tool_calls:[{name:'load_tools',arguments_json:JSON.stringify({groups:['desk'],why:'Inspect asset memory',effort:'mechanical'})}]};
  else if(!data.messages.some(m=>m.role==='tool'&&m.tool_name==='asset_memory'))reply={content:'',tool_calls:[{name:'asset_memory',arguments_json:JSON.stringify({entity:'BTC'})}]};
  else reply={content:'No earlier episodes passed the relevance check.',tool_calls:[]};
  send({method:'thread/tokenUsage/updated',params:{tokenUsage:{last:{inputTokens:120,cachedInputTokens:90,outputTokens:20},modelContextWindow:10000}}});
  send({method:'item/agentMessage/delta',params:{delta:JSON.stringify(reply)}});
  send({method:'turn/completed',params:{turn:{status:'completed'}}});
 }
});
`); chmodSync(bin, 0o700);
const child = spawn(process.execPath, [process.env.RESEARCH_SERVER_SCRIPT || 'research/local-workspace-server.mjs'], {
  cwd: new URL('..', import.meta.url), env: {...process.env, RESEARCH_HOME: home, MARKET_DESK_HOME: home, MARKET_DESK_RESEARCH_STORE: join(home, 'fixture.sqlite'),
    RESEARCH_CODEX_BIN: bin, RECALL_FIXTURE_LOG: log, RESEARCH_FLOW_SCREENER: '0', IRONFLOW_HIP4_RESEARCH_DATASET: ''}, stdio: ['ignore', 'pipe', 'pipe'],
});
child.stderr.resume();
try {
  let url, output = '';
  for await (const chunk of child.stdout) {output += chunk; url = output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0]; if (url) break;}
  assert.ok(url, 'workspace started on a spare port');
  const response = await fetch(url + 'ask', {method: 'POST', headers: {origin: new URL(url).origin, 'content-type': 'application/json'},
    body: JSON.stringify({thread_id: 'f106941e-1a97-460c-a650-e71fcdebc59d', provider: 'codex', question: 'Inspect BTC with asset_memory and summarize only the memory admitted by its judge.'}), signal: AbortSignal.timeout(30000)});
  const body = await response.text(), events = body.trim().split('\n').map(JSON.parse);
  assert.equal(response.status, 200);
  assert.ok(events.some(e => e.type === 'done'), body.slice(-1800));
  const result = events.find(e => e.type === 'evidence' && e.name === 'asset_memory')?.data;
  assert.ok(result, 'the model actually requested the asset-memory tool');
  assert.deepEqual(result.episodes, [], 'rejected stored episodes never enter the tool result');
  assert.equal(result.gate.status, 'checked', 'the per-turn host supplied a functioning recall judge');
  assert.ok(!body.includes('SAVED_EPISODE_SENTINEL'));
  const calls = readFileSync(log, 'utf8').trim().split('\n').map(JSON.parse);
  assert.equal(calls.filter(c => c.kind === 'judge').length, 2, 'automatic recall and the later requested lookup each use the judge');
  console.log('automatic and model-requested memory both honored the rejecting judge; no stored episode leaked');
} finally {
  child.kill('SIGTERM'); if (child.exitCode === null) await once(child, 'exit'); rmSync(home, {recursive: true, force: true});
}
