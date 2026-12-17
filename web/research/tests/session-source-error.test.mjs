import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createEvidenceStore} from '../core/evidence-store.mjs';
import {createSessionJournal} from '../memory/session-journal.mjs';
import {executeCalls} from '../latency/execute-calls.mjs';

test('a failed source observation replays its message and code without another source call',async()=>{
 const home=mkdtempSync(join(tmpdir(),'session-source-error-')),evidence=createEvidenceStore({home});let store,calls=0;
 const identity={model:'scripted'},request=[{function:{name:'fixture_source',arguments:{symbol:'ETH'}}}],sourceCalls={isSource:()=>true,call:async()=>{calls++;return {error:Object.assign(Error('Venue unavailable'),{code:'ETIMEDOUT'})};}};
 const run=async journal=>{const rows=[];for await(const row of executeCalls(request,[],()=>{},undefined,sourceCalls,{labels:{},concurrentReads:new Set(),journal}))rows.push(row);return rows;};
 try{
  store=createSessionJournal({home,evidence});const row=store.enqueue({sessionId:'chat',messageId:'source-once',body:{},identity}),first=await run(store.begin(row.id,identity));
  store.close();store=createSessionJournal({home,evidence});const replay=await run(store.begin(row.id,identity));
  assert.deepEqual(replay,first);assert.equal(replay[0].result.error.message,'Venue unavailable');assert.equal(replay[0].result.error.code,'ETIMEDOUT');assert.equal(calls,1);
 }finally{store?.close();evidence.close();rmSync(home,{recursive:true,force:true});}
});
