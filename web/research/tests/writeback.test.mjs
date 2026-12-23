import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {createEvidenceStore} from '../core/evidence-store.mjs';
import {createSessionJournal} from '../memory/session-journal.mjs';
import {createWriteback,assertWriteback,completionEnvelope} from '../memory/writeback.mjs';
import {assertContract,answerEnvelopeSchema,evidenceRecordSchema} from '../schemas/source-truth.mjs';
const identity={model:'scripted',policy:'fixed'},session={id:'engineering:test',thread_id:null,kind:'engineering_checkpoint',identity};
function fixture(t){const home=mkdtempSync(join(tmpdir(),'research-writeback-')),evidence=createEvidenceStore({home}),store=createSessionJournal({home,evidence});t.after(()=>{store.close();evidence.close();rmSync(home,{recursive:true,force:true});});return {home,evidence,store};}

test('final status, inbox consumption and validated output receipt commit together and remain immutable',async t=>{
 const {home,evidence,store}=fixture(t),row=store.enqueue({sessionId:'chat',messageId:'once',body:{question:'Read a source'},identity}),journal=store.begin(row.id,identity);
 const payload={source:'fixture',observed_at:123,value:25},raw=evidence.put({tool:'fixture_source',args:{symbol:'ETH'},payload,threadId:'chat'});
 await journal.call('source',{},()=>payload,{tool:true});journal.event({type:'evidence_ref',name:'fixture_source',evidence_id:raw});journal.event({type:'answer',text:'The evidence is retained.',stop_reason:'answered'});
 const receipt=journal.finish('finished');assert.equal(receipt.outputs.length,2);assert.equal(receipt.no_output_reason,null);assert.ok(receipt.outputs.every(o=>o.review_state==='untrusted_evidence'));
 assertContract(evidenceRecordSchema,evidence.get(raw));assertWriteback(receipt);assertContract(answerEnvelopeSchema,completionEnvelope(receipt));
 assert.equal(journal.finish('failed','late bookkeeping error').id,receipt.id);assert.equal(store.writeback(row.id).id,receipt.id);
 const db=new DatabaseSync(join(home,'sessions.sqlite'));try{const saved=db.prepare('SELECT t.status,i.consumed_at,w.id FROM session_turns t JOIN inbox i ON i.id=t.inbox_id JOIN session_writebacks w ON w.turn_id=t.id WHERE t.id=?').get(row.id);assert.equal(saved.status,'finished');assert.equal(saved.id,receipt.id);assert.ok(saved.consumed_at!==null);assert.throws(()=>db.prepare('UPDATE session_writebacks SET body=? WHERE id=?').run('{}',receipt.id),/immutable/);assert.throws(()=>db.prepare('DELETE FROM session_writebacks WHERE id=?').run(receipt.id),/cannot be deleted/);}finally{db.close();}
});

test('missing or changed evidence cannot produce a successful write-back',t=>{
 const {evidence,store}=fixture(t),row=store.enqueue({sessionId:'chat',messageId:'missing',body:{},identity}),journal=store.begin(row.id,identity);
 journal.event({type:'evidence_ref',evidence_id:'ev_0000000000000000'});const receipt=journal.finish('finished');assert.equal(receipt.status,'blocked');assert.equal(store.get(row.id).status,'blocked');assert.equal(receipt.no_output_reason.code,'unresolved_output');assert.equal(receipt.unresolved.length,1);
 const id=evidence.put({tool:'fixture',payload:{value:1}}),changed=createWriteback({session,status:'checkpointed',stopReason:'checkpoint',createdAt:1,referenceIds:[id],evidence:{get:id=>({...evidence.get(id),payload:{value:2}})}});assert.equal(changed.outputs.length,0);assert.match(changed.unresolved[0].error,/content address/);
});

test('every no-output terminal state records a reason and the completion envelope points to it',t=>{
 const {store}=fixture(t);for(const status of ['finished','failed','unknown','blocked','cancelled']){const row=store.enqueue({sessionId:'chat',messageId:status,body:{},identity});const receipt=store.finish(row.id,status);assert.equal(receipt.outputs.length,0);assert.ok(receipt.no_output_reason.detail);assert.equal(completionEnvelope(receipt).writeback_id,receipt.id);}
 assert.throws(()=>store.recordEngineeringWriteback({session}),/explicit reason/);
 const checkpoint=store.recordEngineeringWriteback({session,noOutputReason:{code:'review_only',detail:'Reviewed the contract without producing a new artifact.'}});assert.equal(checkpoint.status,'checkpointed');assert.equal(checkpoint.no_output_reason.code,'review_only');
});

test('agent artifacts cannot certify owner adoption and receipt tampering is detected',()=>{
 const proposed={kind:'adr_proposal',authority:'repo',repo_id:'fixture',path:'web/research/adr/0001.md',commit:'a'.repeat(40),sha256:'b'.repeat(64),review_state:'proposed'};
 const options={session,status:'checkpointed',stopReason:'checkpoint',createdAt:1,proposals:[{path:proposed.path}],evidence:{},resolveProposal:()=>proposed};
 const receipt=createWriteback(options);assert.equal(receipt.outputs[0].review_state,'proposed');
 assert.throws(()=>createWriteback({...options,resolveProposal:()=>({...proposed,review_state:'owner_approved'})}),/variant/);
 assert.throws(()=>assertWriteback({...receipt,status:'finished'}),/hash differs/);
});
