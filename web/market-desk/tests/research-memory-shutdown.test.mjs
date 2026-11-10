import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,chmodSync,existsSync,readFileSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {setTimeout as delay} from 'node:timers/promises';

test('closing chat memory cancels a pending provider process',async()=>{
 const home=mkdtempSync(join(tmpdir(),'research-memory-stop-')),marker=join(home,'provider-pid'),fake=join(home,'codex'),script=join(home,'child.mjs');let child,pid;
 try{
  writeFileSync(fake,"#!/usr/bin/env node\nrequire('fs').writeFileSync(process.env.TEST_PROVIDER_PID,String(process.pid));setInterval(()=>{},1000);\n");chmodSync(fake,0o700);
  writeFileSync(script,`import {createChatMemory} from ${JSON.stringify(new URL('../research/chat-memory.mjs',import.meta.url).href)};import {codexModelCall} from ${JSON.stringify(new URL('../../research/core/codex-model.mjs',import.meta.url).href)};const m=createChatMemory({home:process.env.TEST_HOME,modelCall:codexModelCall});m.open('d1504cdd-152e-4544-90ef-fad4f0fc516a').append([{kind:'user',text:'x'.repeat(4000)}]);process.on('SIGTERM',()=>m.close());`);
  child=spawn(process.execPath,[script],{env:{...process.env,TEST_HOME:home,TEST_PROVIDER_PID:marker,RESEARCH_CODEX_BIN:fake},stdio:'ignore'});
  for(let i=0;i<100&&!existsSync(marker);i++)await delay(30);assert.ok(existsSync(marker),'provider process started');pid=Number(readFileSync(marker,'utf8'));const exited=once(child,'exit');child.kill('SIGTERM');const result=await Promise.race([exited.then(()=>true),delay(2000).then(()=>false)]);assert.equal(result,true,'memory shutdown must not wait for a 120-second provider timeout');
 }finally{if(child&&child.exitCode===null&&child.signalCode===null){child.kill('SIGKILL');await once(child,'exit')}if(pid){try{process.kill(pid,'SIGKILL')}catch{}}rmSync(home,{recursive:true,force:true})}
});

for(const [label,module,name] of [['codex','codex-model.mjs','codexModelCall'],['streaming codex','streaming-models.mjs','codexStreamingModelCall']])test(`a ${label} provider that ignores SIGTERM is killed, so shutdown still finishes`,async()=>{
 const home=mkdtempSync(join(tmpdir(),'research-memory-stubborn-')),marker=join(home,'provider-pid'),fake=join(home,'codex'),script=join(home,'child.mjs');let child,pid;
 try{
  writeFileSync(fake,"#!/usr/bin/env node\nprocess.on('SIGTERM',()=>{});require('fs').writeFileSync(process.env.TEST_PROVIDER_PID,String(process.pid));setInterval(()=>{},1000);\n");chmodSync(fake,0o700);
  writeFileSync(script,`import {createChatMemory} from ${JSON.stringify(new URL('../research/chat-memory.mjs',import.meta.url).href)};import {${name}} from ${JSON.stringify(new URL(`../../research/core/${module}`,import.meta.url).href)};const m=createChatMemory({home:process.env.TEST_HOME,modelCall:${name}});m.open('d1504cdd-152e-4544-90ef-fad4f0fc516a').append([{kind:'user',text:'x'.repeat(4000)}]);process.on('SIGTERM',()=>m.close());`);
  child=spawn(process.execPath,[script],{env:{...process.env,TEST_HOME:home,TEST_PROVIDER_PID:marker,RESEARCH_CODEX_BIN:fake},stdio:'ignore'});
  for(let i=0;i<100&&!existsSync(marker);i++)await delay(30);assert.ok(existsSync(marker),'provider process started');pid=Number(readFileSync(marker,'utf8'));const exited=once(child,'exit');child.kill('SIGTERM');const result=await Promise.race([exited.then(()=>true),delay(4000).then(()=>false)]);assert.equal(result,true,'shutdown must not wait on a provider that ignores SIGTERM');
  let alive=true;for(let i=0;i<20&&alive;i++){try{process.kill(pid,0);await delay(50)}catch{alive=false}}assert.equal(alive,false,'the stubborn provider was killed, not orphaned');
 }finally{if(child&&child.exitCode===null&&child.signalCode===null){child.kill('SIGKILL');await once(child,'exit')}if(pid){try{process.kill(pid,'SIGKILL')}catch{}}rmSync(home,{recursive:true,force:true})}
});
