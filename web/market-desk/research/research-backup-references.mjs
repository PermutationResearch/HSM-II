// Resolve saved chat references from the copied stores, never from the live home. Hashes prove the result is still
// the one named by its content address; the manifest alone cannot detect a dangling cross-file reference.
import {existsSync,readdirSync,readFileSync} from 'node:fs';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {evidenceHandle} from '../../research/core/evidence-store.mjs';
const HANDLE=/^ev_[0-9a-f]{16}$/;
export function chatFiles(home){const out=[];for(const dir of ['research-chats','research-chats/trash']){const path=join(home,dir);if(existsSync(path))for(const item of readdirSync(path,{withFileTypes:true}))if(item.isFile()&&item.name.endsWith('.sqlite'))out.push(join(dir,item.name))}return out.sort()}
export function checkBackupReferences(home){
 const problems=[],cache=new Map();let evidence,packed=0,contexts=0,tasks=0;
 if(existsSync(join(home,'evidence.sqlite')))evidence=new DatabaseSync(join(home,'evidence.sqlite'),{readOnly:true});
 const hasEvidence=evidence?.prepare("SELECT 1 FROM sqlite_master WHERE name='evidence'").get(),hasSpills=evidence?.prepare("SELECT 1 FROM sqlite_master WHERE name='evidence_spills'").get();
 function check(id,where,expected){try{if(!HANDLE.test(id))throw Error('invalid evidence handle');let row=cache.get(id);if(!row){row=hasEvidence&&evidence.prepare('SELECT tool,args,body FROM evidence WHERE id=?').get(id);if(!row)throw Error('missing evidence');const body=hasSpills&&evidence.prepare('SELECT 1 FROM evidence_spills WHERE id=?').get(id)?readFileSync(join(home,'evidence-blobs',id+'.json'),'utf8'):row.body;if(evidenceHandle(row.tool,JSON.parse(row.args),body)!==id)throw Error('evidence hash differs');JSON.parse(body);cache.set(id,row)}if(expected&&(row.tool!==expected.name||row.args!==JSON.stringify(expected.args)))throw Error('evidence tool or arguments differ')}catch(error){problems.push(`${where}: ${id}: ${error.message}`)}}
 try{
  for(const relative of chatFiles(home)){const db=new DatabaseSync(join(home,relative),{readOnly:true});try{if(!db.prepare("SELECT 1 FROM sqlite_master WHERE name='messages'").get())continue;for(const row of db.prepare("SELECT i,kind,text FROM messages WHERE kind IN ('tool','context')").all()){let value;try{value=JSON.parse(row.text)}catch{if(row.kind==='tool')problems.push(`${relative}:${row.i}: invalid tool JSON`);continue}const where=`${relative}:${row.i}`;if(row.kind==='tool'&&Object.keys(value??{}).join()==='name,args,evidence_id'){packed++;check(value.evidence_id,where,value)}if(row.kind==='context'&&value?.schema==='research_workbench/v1')for(const key of ['evidence_id','previous_evidence_id'])if(value[key]){contexts++;check(value[key],where)}}}finally{db.close()}}
  const path=join(home,'async-tasks.sqlite');if(existsSync(path)){const db=new DatabaseSync(path,{readOnly:true});try{if(db.prepare("SELECT 1 FROM sqlite_master WHERE name='async_tasks'").get())for(const row of db.prepare('SELECT id,evidence_id FROM async_tasks WHERE evidence_id IS NOT NULL').all()){tasks++;check(row.evidence_id,`async task ${row.id}`)}}finally{db.close()}}
 }finally{evidence?.close()}
 return {packed_tool_references:packed,workbench_references:contexts,task_references:tasks,unique_evidence_checked:cache.size,problems};
}
