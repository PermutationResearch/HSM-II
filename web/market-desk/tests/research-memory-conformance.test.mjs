// The research chat's own memory (web/research/memory/, copied from Company OS on 2026-11-11) still follows the shared
// OptChat contract: its limits and placeholder match docs/company-os/optchat.v1.json, and it replays every ranking
// case and scenario step of docs/company-os/optchat.v1.conformance.json. The host reads the docs; the package cannot.
// Not covered: the contract's kinds. The research chat also writes `context` rows, which the contract does not list.
import assert from 'node:assert/strict';
import {readFileSync,mkdtempSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {test} from 'node:test';
import {Memory,DEFAULT_LIMITS,PLACEHOLDER} from '../../research/memory/memory.mjs';
import {mostDuePair} from '../../research/memory/memory-core.mjs';

const doc=name=>JSON.parse(readFileSync(new URL(`../../../docs/company-os/${name}`,import.meta.url),'utf8'));

test('limits and the unbuilt placeholder match the contract',()=>{
 const contract=doc('optchat.v1.json');
 assert.equal(contract.algorithm,'optchat-binary-v1');
 assert.equal(DEFAULT_LIMITS.node,contract.limits.node_bytes);
 assert.equal(DEFAULT_LIMITS.view,contract.limits.view_bytes);
 assert.equal(DEFAULT_LIMITS.cap,contract.limits.message_cap_chars);
 assert.equal(PLACEHOLDER,contract.unbuilt_placeholder);
});

test('every ranking case picks the fixture\'s pair',()=>{
 const {ranking}=doc('optchat.v1.conformance.json');
 assert.ok(ranking.length>0,'fixture: ranking cases present');
 for(const {name,total,view,expected} of ranking)assert.equal(mostDuePair(view.map(([l,i])=>({l,i})),total,()=>true),expected,name);
});

test('the scenario replays step by step: view, bytes and batch target',()=>{
 const {scenario:{limits,steps}}=doc('optchat.v1.conformance.json'),dir=mkdtempSync(join(tmpdir(),'research-optchat-'));
 assert.ok(steps.length>0,'fixture: scenario steps present');
 const memory=Memory.open(join(dir,'memory.sqlite'),{summarize:async()=>{throw Error('the scenario builds every node explicitly')},limits:{node:limits.node_bytes,view:limits.view_bytes},now:()=>new Date(0)});
 memory.pump=()=>{};
 try{
  steps.forEach((step,n)=>{
   if(step.append)memory.append([step.append]);
   else{const [l,i,text]=step.build;memory.save(l,i,text)}
   assert.deepEqual({view:memory.view.map(({l,i})=>[l,i]),bytes:memory.viewBytes(),target:memory.viewTarget??null},{view:step.view,bytes:step.bytes,target:step.target},`step ${n}`);
  });
 }finally{memory.close();rmSync(dir,{recursive:true,force:true})}
});
