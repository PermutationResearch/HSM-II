import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {createSessionJournal} from '../memory/session-journal.mjs';
import {createEvidenceStore} from '../core/evidence-store.mjs';

const identity={runtime:'fixed',model:'scripted',policy:{version:1}};
const snapshot='a'.repeat(64),nestedSnapshot='b'.repeat(64);
function fixture(t,options={}){
 const home=mkdtempSync(join(tmpdir(),'research-snapshot-pins-')),evidence=createEvidenceStore({home});
 const store=createSessionJournal({home,evidence,...options});
 t.after(()=>{store.close();evidence.close();rmSync(home,{recursive:true,force:true})});
 const read=()=>{const db=new DatabaseSync(join(home,'sessions.sqlite'),{readOnly:true});try{return db.prepare('SELECT id,snapshots FROM sessions ORDER BY id').all().map(row=>({id:row.id,snapshots:JSON.parse(row.snapshots)}))}finally{db.close()}};
 return {home,evidence,store,read};
}
const wire=(name,payload)=>({name,args:{},result:{result:{structuredContent:payload}}});
const request=(sessionId,messageId,parentId=null,taskId=null)=>({sessionId,messageId,body:{question:'Read pinned observations'},identity,parentId,taskId});

test('a child tool result records its snapshot without a host callback and replay does not add another pin',async t=>{
 const f=fixture(t),parent=f.store.enqueue(request('parent','question'));
 const child=f.store.enqueue(request('child','child-question',parent.id,'task-1'));
 const payload={snapshot:{id:snapshot},evaluated_at:123,outcome_known_at:100};
 await f.store.begin(child.id,identity).call('tool',{},()=>wire('research_workspace',payload),{tool:true});
 assert.deepEqual(f.read().find(row=>row.id==='child').snapshots,[{snapshot_id:snapshot,as_of:123,outcome_cutoff:100}]);
 await f.store.begin(child.id,identity).call('tool',{},()=>{throw Error('Repeated external call')},{tool:true});
 assert.equal(f.read().find(row=>row.id==='child').snapshots.length,1);
});

test('run_code pins retained inner evidence even when the code fails after fetching it',async t=>{
 const f=fixture(t),row=f.store.enqueue(request('parent','question'));
 const args={snapshot_id:nestedSnapshot},payload={snapshot_id:nestedSnapshot,evaluated_at:456,outcome_known_at:400};
 const evidence_id=f.evidence.put({tool:'research_workspace',args,payload});
 const result={kind:'code_run',ok:false,error:'Calculation failed after source read',receipts:[{tool:'research_workspace',args,evidence_id}]};
 await f.store.begin(row.id,identity).call('tool',{},()=>wire('run_code',result),{tool:true});
 assert.deepEqual(f.read()[0].snapshots,[{snapshot_id:nestedSnapshot,as_of:456,outcome_cutoff:400}]);
});

test('failed requests do not pin an unconfirmed snapshot supplied only in arguments',async t=>{
 const f=fixture(t),row=f.store.enqueue(request('parent','question'));
 const result={name:'research_workspace',args:{snapshot_id:snapshot},result:{result:{isError:true,structuredContent:{snapshot_id:snapshot},content:[{text:'Unknown snapshot'}]}}};
 await f.store.begin(row.id,identity).call('tool',{},()=>result,{tool:true});
 assert.deepEqual(f.read()[0].snapshots,[]);
});


test('the result commit already contains pins before a host result callback can run',async t=>{
 let f,observed=false;
 f=fixture(t,{onWrite:phase=>{if(phase==='result'){observed=true;assert.equal(f.read()[0].snapshots[0].snapshot_id,snapshot)}}});
 const row=f.store.enqueue(request('parent','question'));
 await f.store.begin(row.id,identity).call('tool',{},()=>wire('research_workspace',{snapshot_id:snapshot}),{tool:true});
 assert.equal(observed,true);
});

test('a mismatched nested receipt cannot pin a snapshot or cause another source call on replay',async t=>{
 const f=fixture(t),row=f.store.enqueue(request('parent','question'));let calls=0;
 const evidence_id=f.evidence.put({tool:'research_workspace',args:{product:'trenches'},payload:{snapshot_id:snapshot}});
 const value=wire('run_code',{kind:'code_run',receipts:[{tool:'research_workspace',args:{product:'thelma'},evidence_id}]});
 const run=()=>{calls++;return value};
 await assert.rejects(f.store.begin(row.id,identity).call('tool',{},run,{tool:true}),/identity differs/);
 assert.deepEqual(f.read()[0].snapshots,[]);
 await assert.rejects(f.store.begin(row.id,identity).call('tool',{},run,{tool:true}),/identity differs/);
 assert.equal(calls,1);
});
