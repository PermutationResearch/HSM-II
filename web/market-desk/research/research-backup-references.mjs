// Resolve saved chat references from the copied stores, never from the live home. Hashes prove the result is still
// the one named by its content address; the manifest alone cannot detect a dangling cross-file reference.
import {existsSync,readdirSync,readFileSync} from 'node:fs';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {evidenceHandle} from '../../research/core/evidence-store.mjs';
import {createHash} from 'node:crypto';
import {assertWriteback} from '../../research/memory/writeback.mjs';
const HANDLE=/^ev_[0-9a-f]{16}$/;

export function chatFiles(home){
 const out=[];
 for(const dir of ['research-chats','research-chats/trash']){
  const path=join(home,dir);
  if(existsSync(path))for(const item of readdirSync(path,{withFileTypes:true})){
   if(item.isFile()&&item.name.endsWith('.sqlite'))out.push(join(dir,item.name));
  }
 }
 return out.sort();
}

export function checkBackupReferences(home){
 const problems=[],cache=new Map();
 let evidence,packed=0,contexts=0,tasks=0,nested=0,children=0,writebacks=0,external=0;
 if(existsSync(join(home,'evidence.sqlite')))evidence=new DatabaseSync(join(home,'evidence.sqlite'),{readOnly:true});
 const hasEvidence=evidence?.prepare("SELECT 1 FROM sqlite_master WHERE name='evidence'").get();
 const hasSpills=evidence?.prepare("SELECT 1 FROM sqlite_master WHERE name='evidence_spills'").get();

 function check(id,where,expected){
  try{
   if(!HANDLE.test(id))throw Error('invalid evidence handle');
   let row=cache.get(id),payload;
   if(!row){
    row=hasEvidence&&evidence.prepare('SELECT tool,args,body FROM evidence WHERE id=?').get(id);
    if(!row)throw Error('missing evidence');
    const spilled=hasSpills&&evidence.prepare('SELECT 1 FROM evidence_spills WHERE id=?').get(id);
    const body=spilled?readFileSync(join(home,'evidence-blobs',id+'.json'),'utf8'):row.body;
    if(evidenceHandle(row.tool,JSON.parse(row.args),body)!==id)throw Error('evidence hash differs');
    payload=JSON.parse(body);
    cache.set(id,{tool:row.tool,args:row.args,sha256:createHash('sha256').update(row.tool+'\n'+row.args+'\n'+body).digest('hex')});
   }
   if(expected&&(row.tool!==expected.name||row.args!==JSON.stringify(expected.args)))throw Error('evidence tool or arguments differ');
   if(row.tool==='run_code'&&payload?.kind==='code_run')checkReceipts(payload,where);
   if(row.tool==='durable_tool_result'&&payload?.name==='run_code'&&payload.result?.result?.structuredContent?.kind==='code_run')checkReceipts(payload.result.result.structuredContent,where);
  }catch(error){problems.push(`${where}: ${id}: ${error.message}`)}
 }

 function checkReceipts(payload,where){
  for(const [index,receipt] of (payload.receipts||[]).entries())if(receipt?.evidence_id){
   nested++;
   check(receipt.evidence_id,`${where}: run_code receipt ${index+1}`,{name:receipt.tool,args:receipt.args??{}});
  }
 }

 try{
  for(const relative of chatFiles(home)){
   const db=new DatabaseSync(join(home,relative),{readOnly:true});
   try{
    if(!db.prepare("SELECT 1 FROM sqlite_master WHERE name='messages'").get())continue;
    for(const row of db.prepare("SELECT i,kind,text FROM messages WHERE kind IN ('tool','context')").all()){
     let value;
     try{value=JSON.parse(row.text)}catch{if(row.kind==='tool')problems.push(`${relative}:${row.i}: invalid tool JSON`);continue}
     const where=`${relative}:${row.i}`;
     if(row.kind==='tool'&&Object.keys(value??{}).join()==='name,args,evidence_id'){
      packed++;
      check(value.evidence_id,where,value);
     }
     if(row.kind==='tool'&&value?.name==='run_code'&&value.payload?.kind==='code_run')checkReceipts(value.payload,where);
     if(row.kind==='context'&&value?.schema==='research_workbench/v1'){
      for(const key of ['evidence_id','previous_evidence_id'])if(value[key]){contexts++;check(value[key],where)}
     }
    }
   }finally{db.close()}
  }
  const path=join(home,'async-tasks.sqlite');
  if(existsSync(path)){
   const db=new DatabaseSync(path,{readOnly:true});
   try{
    if(db.prepare("SELECT 1 FROM sqlite_master WHERE name='async_tasks'").get()){
     for(const row of db.prepare('SELECT id,evidence_id FROM async_tasks WHERE evidence_id IS NOT NULL').all()){
      tasks++;
      check(row.evidence_id,`async task ${row.id}`);
     }
    }
   }finally{db.close()}
  }
  const sessions=join(home,'sessions.sqlite');
  if(existsSync(sessions)){
   const db=new DatabaseSync(sessions,{readOnly:true});
   try{
    if(db.prepare("SELECT 1 FROM sqlite_master WHERE name='session_writebacks'").get())for(const row of db.prepare('SELECT id,body FROM session_writebacks').all()){
     try{const receipt=assertWriteback(JSON.parse(row.body));if(receipt.id!==row.id)throw Error('write-back id differs');writebacks++;
      for(const output of receipt.outputs){if(output.kind!=='evidence'){external++;continue;}check(output.id,'write-back '+row.id);const stored=cache.get(output.id);if(stored&&(stored.tool!==output.tool||stored.sha256!==output.sha256))problems.push('write-back '+row.id+': evidence digest differs '+output.id);}
     }catch(error){problems.push('write-back '+row.id+': '+error.message);}
    }
    if(db.prepare("SELECT 1 FROM sqlite_master WHERE name='session_steps'").get()){
     for(const row of db.prepare('SELECT turn_id,key,evidence_id FROM session_steps WHERE evidence_id IS NOT NULL').all()){
      tasks++;check(row.evidence_id,`session ${row.turn_id}:${row.key}`);
     }
     for(const row of db.prepare("SELECT turn_id,value FROM session_steps WHERE key='child-result' AND status='done'").all()){
      try{const result=JSON.parse(row.value);if(result.schema!=='research-child-result/v1'||!Array.isArray(result.receipts))throw Error('invalid child receipt');
       for(const receipt of result.receipts){children++;check(receipt.evidence_id,'child '+row.turn_id,{name:receipt.tool,args:receipt.args});}
      }catch(error){problems.push('child '+row.turn_id+': '+error.message);}
     }
    }
    if(db.prepare('PRAGMA table_info(session_turns)').all().some(c=>c.name==='parent_turn_id')){
     const path=join(home,'async-tasks.sqlite'),registry=existsSync(path)?new DatabaseSync(path,{readOnly:true}):null;
     try{for(const row of db.prepare('SELECT t.id,t.task_id,p.session_id FROM session_turns t JOIN session_turns p ON p.id=t.parent_turn_id').all()){
      const task=registry?.prepare('SELECT kind,thread_id FROM async_tasks WHERE id=?').get(row.task_id);
      if(!task||task.kind!=='agent'||task.thread_id!==row.session_id)problems.push('child '+row.id+': missing or mismatched task '+row.task_id);
     }}finally{registry?.close();}
    }
   }finally{db.close()}
  }
 }finally{evidence?.close()}
 return {packed_tool_references:packed,workbench_references:contexts,task_references:tasks,child_references:children,writebacks_checked:writebacks,external_artifacts_not_revalidated:external,nested_references:nested,unique_evidence_checked:cache.size,problems};
}
