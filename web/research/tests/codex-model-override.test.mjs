import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, chmodSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { codexStreamingModelCall } from '../models/streaming-models.mjs';

test('passes the requested model to the Codex thread', async t => {
 const dir=mkdtempSync(join(tmpdir(),'codex-model-')); t.after(()=>rmSync(dir,{recursive:true,force:true})); const bin=join(dir,'codex');
 writeFileSync(bin,`#!/usr/bin/env node
let b=''; process.stdin.on('data',c=>{b+=c;let i;while((i=b.indexOf('\\n'))>=0){const m=JSON.parse(b.slice(0,i));b=b.slice(i+1);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2){if(m.params.model!=='gpt-6-luna')process.exit(2);console.log(JSON.stringify({id:2,result:{thread:{id:'t'},model:'gpt-6-luna'}}));}if(m.id===3){console.log(JSON.stringify({method:'item/completed',params:{item:{type:'agentMessage',id:'f',phase:'final_answer',text:'{"content":"ok","tool_calls":[]}'}}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});\n`);
 chmodSync(bin,0o755);
 const reply=await codexStreamingModelCall({messages:[],tools:[]},{command:bin,modelOverride:'gpt-6-luna'});
 assert.equal(reply.content,'ok');
});
