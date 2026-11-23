import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createChatMemory} from '../research/chat-memory.mjs';
import {createSessionJournal} from '../../research/memory/session-journal.mjs';
import {createEvidenceStore} from '../../research/core/evidence-store.mjs';
const THREAD='9a456af7-319f-43fc-81dc-23b58adf199d',identity={model:'scripted',policy:'fixed'};

test('saved chat metadata follows durable message keys, preserves legacy turns and names only the current question',async()=>{
 const home=mkdtempSync(join(tmpdir(),'session-projection-')),evidence=createEvidenceStore({home}),store=createSessionJournal({home,evidence}),memory=createChatMemory({home,evidence,sessionState:(id,thread)=>store.state(id,thread),modelCall:async()=>({content:'Fixture summary'})});
 try{
  const row=store.enqueue({sessionId:THREAD,messageId:'once',body:{},identity}),journal=store.begin(row.id,identity),chat=journal.memory(memory.open(THREAD));
  chat.append([{kind:'user',text:'Imported history'},{kind:'talk',text:'A historical response.'},{kind:'user',text:'Current question'}]);
  let listed=memory.list();assert.deepEqual(listed.errors,[]);let turns=listed.threads[0].turns;
  assert.equal(turns[0].session,undefined);assert.equal(turns[1].session.turn_id,row.id);assert.equal(turns[1].message_id,'once');assert.equal(turns[1].session.status,'running');assert.ok(!turns[1].events.some(e=>e.type==='error'));
  chat.append([{kind:'talk',text:'A draft saved before the interruption.'}]);store.finish(row.id,'unknown','The provider reply was interrupted; no call was repeated.');
  listed=memory.list();turns=listed.threads[0].turns;assert.equal(turns[1].session.status,'unknown');assert.equal(turns[1].session.writeback_id,store.writeback(row.id).id);assert.ok(turns[1].events.some(e=>e.type==='answer'));assert.ok(turns[1].events.some(e=>e.type==='error'&&e.text.includes('no call was repeated')));
 }finally{memory.close();store.close();evidence.close();rmSync(home,{recursive:true,force:true});}
});
