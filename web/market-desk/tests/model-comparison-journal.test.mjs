import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createEvidenceStore} from '../../research/core/evidence-store.mjs';
import {createSessionJournal} from '../../research/memory/session-journal.mjs';
import {createModelComparisonService} from '../research/model-comparison-service.mjs';
const identity={model:'scripted',policy:'fixed'};

test('comparison replay preserves perspectives, repairs, synthesis and inspection without repeating calls',async()=>{
 const home=mkdtempSync(join(tmpdir(),'comparison-journal-')),evidence=createEvidenceStore({home});let store,crash=true,calls=0,inspections=0,reputations=0;
 const compare=createModelComparisonService({calls:Object.fromEntries(['a','b'].map(id=>[id,async input=>{calls++;return {content:input.messages[0].content.startsWith('Answer the question')?'The price is 999 dollars.':'The outlook remains uncertain.'};}])),inspector:async()=>{inspections++;return {status:'inspected'};},reputationLookup:async()=>{reputations++;return {status:'found'};}});
 const body={question:'Explain the outlook',context:'Untrusted fixture',providers:['a','b'],inspect:true,reputationSubject:'fixture'};
 try{
  store=createSessionJournal({home,evidence,onWrite:(kind,key)=>{if(crash&&kind==='result'&&key==='model:comparison:a:2'){crash=false;throw Error('crash after synthesis commit');}}});
  const row=store.enqueue({sessionId:'comparison',messageId:'once',body,identity});
  const interrupted=await compare({...body,journal:store.begin(row.id,identity)});assert.equal(interrupted.synthesis.status,'unavailable');assert.equal(crash,false);
  assert.equal(calls,5);store.close();store=createSessionJournal({home,evidence});
  const result=await compare({...body,journal:store.begin(row.id,identity)});
  assert.equal(result.synthesis.status,'answered');assert.ok(result.results.every(r=>!r.answer.includes('999')));
  assert.equal(calls,5);assert.equal(inspections,1);assert.equal(reputations,1);
  assert.equal(store.begin(row.id,identity).modelRecords().length,5);
 }finally{store?.close();evidence.close();rmSync(home,{recursive:true,force:true});}
});

test('an interrupted comparison call stays unknown and does not disappear into an ordinary partial comparison',async()=>{
 const home=mkdtempSync(join(tmpdir(),'comparison-unknown-')),evidence=createEvidenceStore({home});let store,calls=0,crash=true;
 const compare=createModelComparisonService({calls:{a:async()=>{calls++;return {content:'Uncertain.'};},b:async()=>{calls++;return {content:'Uncertain.'};}}}),body={question:'Explain',providers:['a','b']};
 try{
  store=createSessionJournal({home,evidence,onWrite:(kind,key)=>{if(crash&&kind==='intent'&&key==='model:comparison:a:0'){crash=false;throw Error('crash before provider dispatch');}}});
  const row=store.enqueue({sessionId:'comparison',messageId:'once',body,identity});
  await compare({...body,journal:store.begin(row.id,identity)});const before=calls;
  store.close();store=createSessionJournal({home,evidence});
  await assert.rejects(compare({...body,journal:store.begin(row.id,identity)}),error=>error.name==='ReplayStopped'&&error.status==='unknown');
  assert.equal(calls,before);
 }finally{store?.close();evidence.close();rmSync(home,{recursive:true,force:true});}
});
