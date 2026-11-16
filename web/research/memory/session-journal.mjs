// Durable controller checkpoints, not a saved JavaScript stack. One service owns this store.
// Intent commits before I/O. A missing result is unknown and is never silently retried.
import {DatabaseSync} from 'node:sqlite';
import {mkdirSync,chmodSync} from 'node:fs';
import {join} from 'node:path';
import {createHash,randomUUID} from 'node:crypto';
import {AsyncLocalStorage} from 'node:async_hooks';
import {createWriteback,assertWriteback} from './writeback.mjs';

const json=value=>JSON.stringify(value??null);
const hash=value=>createHash('sha256').update(json(value)).digest('hex');
const TERMINAL=new Set(['finished','failed','unknown','blocked','cancelled']);
export class ReplayStopped extends Error {
  constructor(message,status='unknown'){super(message);this.name='ReplayStopped';this.status=status;}
}

export function createSessionJournal({home,evidence,resolveProposal=null,now=Date.now,monotonic=()=>performance.now(),onWrite=()=>{}}){
  mkdirSync(home,{recursive:true,mode:0o700});
  const path=join(home,'sessions.sqlite'),db=new DatabaseSync(path);chmodSync(path,0o600);
  db.exec(`PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
    CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY,product TEXT NOT NULL,last_log INTEGER,snapshots TEXT NOT NULL DEFAULT '[]',status TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS inbox(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES sessions(id),message_key TEXT NOT NULL,body TEXT NOT NULL,received_at INTEGER NOT NULL,consumed_at INTEGER,UNIQUE(session_id,message_key));
    CREATE TABLE IF NOT EXISTS session_turns(id TEXT PRIMARY KEY,inbox_id TEXT NOT NULL UNIQUE REFERENCES inbox(id),session_id TEXT NOT NULL REFERENCES sessions(id),identity TEXT NOT NULL,status TEXT NOT NULL,started_at INTEGER,finished_at INTEGER,error TEXT);
    CREATE TABLE IF NOT EXISTS session_steps(turn_id TEXT NOT NULL REFERENCES session_turns(id),key TEXT NOT NULL,kind TEXT NOT NULL,input TEXT NOT NULL,status TEXT NOT NULL,value TEXT,evidence_id TEXT,rank INTEGER,error TEXT,PRIMARY KEY(turn_id,key));
    CREATE TABLE IF NOT EXISTS session_log(i INTEGER PRIMARY KEY AUTOINCREMENT,session_id TEXT NOT NULL,turn_id TEXT NOT NULL,kind TEXT NOT NULL,body TEXT NOT NULL,at INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS session_writebacks(id TEXT PRIMARY KEY,turn_id TEXT UNIQUE REFERENCES session_turns(id),session_ref TEXT NOT NULL,body TEXT NOT NULL,created_at INTEGER NOT NULL);
    CREATE TRIGGER IF NOT EXISTS session_writebacks_no_update BEFORE UPDATE ON session_writebacks BEGIN SELECT RAISE(ABORT,'write-back receipts are immutable'); END;
    CREATE TRIGGER IF NOT EXISTS session_log_no_update BEFORE UPDATE ON session_log BEGIN SELECT RAISE(ABORT,'session log is append only'); END;
    CREATE TRIGGER IF NOT EXISTS session_log_no_delete BEFORE DELETE ON session_log BEGIN SELECT RAISE(ABORT,'session log is append only'); END;`);
  for(const table of ['sessions','inbox','session_turns','session_steps','session_writebacks'])db.exec(`CREATE TRIGGER IF NOT EXISTS ${table}_no_delete BEFORE DELETE ON ${table} BEGIN SELECT RAISE(ABORT,'research session history cannot be deleted'); END;`);
  if(!db.prepare('PRAGMA table_info(session_steps)').all().some(c=>c.name==='elapsed_ms'))db.exec('ALTER TABLE session_steps ADD COLUMN elapsed_ms REAL');
  for(const column of ['parent_turn_id TEXT REFERENCES session_turns(id)','task_id TEXT'])if(!db.prepare('PRAGMA table_info(session_turns)').all().some(c=>c.name===column.split(' ')[0]))db.exec(`ALTER TABLE session_turns ADD COLUMN ${column}`);
  db.exec('CREATE UNIQUE INDEX IF NOT EXISTS child_task_unique ON session_turns(task_id) WHERE parent_turn_id IS NOT NULL');
  db.exec('CREATE INDEX IF NOT EXISTS session_events_by_turn ON session_log(turn_id,kind,i)');
  function transaction(fn){db.exec('BEGIN IMMEDIATE');try{const result=fn();db.exec('COMMIT');return result}catch(e){db.exec('ROLLBACK');throw e}}
  function append(session,turn,kind,body){
    const result=db.prepare('INSERT INTO session_log(session_id,turn_id,kind,body,at) VALUES(?,?,?,?,?)').run(session,turn,kind,json(body),now());
    db.prepare('UPDATE sessions SET last_log=? WHERE id=?').run(Number(result.lastInsertRowid),session);
    return Number(result.lastInsertRowid);
  }
  function enqueue({sessionId,messageId,body,identity,product='research',parentId=null,taskId=null}){
    if(typeof sessionId!=='string'||!sessionId||typeof messageId!=='string'||!messageId||messageId.length>200)throw Error('Session and message ids are required');
    const id=hash([sessionId,messageId]);
    transaction(()=>{
      if(parentId){const parent=get(parentId);if(!parent||parent.parent_turn_id)throw Error('Child sessions are limited to one level');if(!taskId)throw Error('A child session needs its task id');}
      db.prepare("INSERT OR IGNORE INTO sessions(id,product,status) VALUES(?,?,'idle')").run(sessionId,product);
      const previous=db.prepare('SELECT body FROM inbox WHERE id=?').get(id);
      if(previous){if(previous.body!==json(body))throw Error('Message id reused with a different body');const saved=get(id);if(saved.parent_turn_id!==parentId||saved.task_id!==taskId)throw Error('Message id belongs to another parent or task');return;}
      db.prepare('INSERT INTO inbox(id,session_id,message_key,body,received_at) VALUES(?,?,?,?,?)').run(id,sessionId,messageId,json(body),now());
      db.prepare("INSERT INTO session_turns(id,inbox_id,session_id,identity,status,parent_turn_id,task_id) VALUES(?,?,?,?,'queued',?,?)").run(id,id,sessionId,json(identity),parentId,taskId);
      append(sessionId,id,'received',{message_id:messageId});
    });onWrite('received',id);return get(id);
  }
  const get=id=>{
    const row=db.prepare('SELECT t.*,i.body,i.message_key FROM session_turns t JOIN inbox i ON i.id=t.inbox_id WHERE t.id=?').get(id);
    return row?{...row,body:JSON.parse(row.body),identity:JSON.parse(row.identity)}:null;
  };
  function writeback(id){const row=db.prepare('SELECT body FROM session_writebacks WHERE id=? OR turn_id=?').get(id,id);return row?assertWriteback(JSON.parse(row.body)):null;}
  function saveWriteback(receipt,turnId=null){assertWriteback(receipt);db.prepare('INSERT OR IGNORE INTO session_writebacks(id,turn_id,session_ref,body,created_at) VALUES(?,?,?,?,?)').run(receipt.id,turnId,receipt.session.id,json(receipt),receipt.created_at);}
  const events=id=>db.prepare("SELECT i,body FROM session_log WHERE turn_id=? AND kind='event' ORDER BY i").all(id).map(r=>({i:r.i,event:JSON.parse(r.body)}));
  function recordEvent(id,event,seen=new Map(events(id).map(r=>[hash(r.event),r.i]))){
    const key=hash(event);if(seen.has(key))return {i:seen.get(key),event};
    const row=get(id);if(!row)throw Error('Session turn not found');
    const i=transaction(()=>append(row.session_id,id,'event',event));seen.set(key,i);onWrite('event',event.type);return {i,event};
  }
  function finish(id,status,error=null){
    if(!TERMINAL.has(status))throw Error('Invalid terminal status');
    const receipt=transaction(()=>{const row=get(id);if(!row)return null;if(TERMINAL.has(row.status))return writeback(id);
      const events=db.prepare("SELECT body FROM session_log WHERE turn_id=? AND kind='event' ORDER BY i").all(id).map(r=>JSON.parse(r.body));
      const references=db.prepare('SELECT evidence_id FROM session_steps WHERE turn_id=? AND evidence_id IS NOT NULL').all(id).map(r=>r.evidence_id);
      for(const event of events)if(event.type==='evidence_ref'&&event.evidence_id)references.push(event.evidence_id);
      for(const r of db.prepare("SELECT value FROM session_steps WHERE turn_id=? AND key='child-result' AND status='done'").all(id))for(const ref of JSON.parse(r.value).receipts??[])references.push(ref.evidence_id);
      const calls=db.prepare("SELECT value FROM session_steps WHERE turn_id=? AND kind LIKE 'model:%' AND status='done' ORDER BY rank").all(id).flatMap(r=>JSON.parse(r.value).records??[]);
      const stopReason=status==='finished'?events.findLast(e=>e.type==='answer')?.stop_reason??'answered':status==='failed'?calls.findLast(c=>c.ok===false)?.stop_reason??'error':status;
      const saved=createWriteback({session:{id,thread_id:row.session_id,kind:'research_turn',identity:row.identity},status,stopReason,createdAt:Math.floor(now()/1000),referenceIds:references,evidence});
      if(saved.status!==status){status=saved.status;error='Write-back could not verify every output: '+saved.unresolved.map(r=>r.reference).join(', ');}
      saveWriteback(saved,id);append(row.session_id,id,'final',{status,error,writeback_id:saved.id});
      db.prepare('UPDATE session_turns SET status=?,finished_at=?,error=? WHERE id=?').run(status,now(),error,id);
      db.prepare('UPDATE inbox SET consumed_at=? WHERE id=?').run(now(),row.inbox_id);
      db.prepare("UPDATE sessions SET status='idle' WHERE id=?").run(row.session_id);
      return saved;
    });onWrite('final',id);return receipt;
  }
  function begin(id,identity){
    const row=get(id);if(!row||TERMINAL.has(row.status))throw Error('Turn is not runnable');
    if(json(identity)!==json(row.identity)){finish(id,'blocked','Runtime or policy changed; resume requires the original identity');throw new ReplayStopped('Runtime or policy changed; saved turn was blocked','blocked');}
    transaction(()=>{db.prepare("UPDATE session_turns SET status='running',started_at=COALESCE(started_at,?) WHERE id=?").run(now(),id);db.prepare("UPDATE sessions SET status='running' WHERE id=?").run(row.session_id);append(row.session_id,id,'wake',{identity});});
    onWrite('wake',id);
    let elapsed=0,anchor=monotonic();
    const clock=()=>elapsed+Math.max(0,monotonic()-anchor);
    const restoreClock=saved=>{elapsed=Math.max(clock(),saved.elapsed_ms??0);anchor=monotonic();};
    const counters=new Map(),scope=new AsyncLocalStorage(),seenEvents=new Map(events(id).map(r=>[hash(r.event),r.i]));
    const next=kind=>{const qualified=scope.getStore()?scope.getStore()+'/'+kind:kind,n=counters.get(qualified)??0;counters.set(qualified,n+1);return `${qualified}:${n}`;};
    const step=key=>db.prepare('SELECT * FROM session_steps WHERE turn_id=? AND key=?').get(id,key);
    function intent(key,kind,input){
      const encoded=json(input),old=step(key);
      if(old){if(old.kind!==kind||old.input!==encoded)throw new ReplayStopped(`Replay diverged at ${key}`,'blocked');return old;}
      transaction(()=>{db.prepare("INSERT INTO session_steps(turn_id,key,kind,input,status) VALUES(?,?,?,?,'pending')").run(id,key,kind,encoded);append(row.session_id,id,'intent',{key,kind,input});});
      onWrite('intent',key);return null;
    }
    function complete(key,value,{tool=false}={}){
      // Evidence commits first. An interrupted second commit can leave an orphan result, never a dangling handle.
      let handle=null;if(tool){handle=evidence.put({tool:'durable_tool_result',args:{turn_id:id,key},payload:value,threadId:row.session_id});if(!handle)throw Error('Durable result could not be retained');onWrite('evidence',key);}
      transaction(()=>{const rank=db.prepare('SELECT COALESCE(MAX(rank),0)+1 AS n FROM session_steps WHERE turn_id=?').get(id).n;
        db.prepare("UPDATE session_steps SET status='done',value=?,evidence_id=?,rank=?,elapsed_ms=? WHERE turn_id=? AND key=? AND status='pending'").run(tool?null:json(value),handle,rank,clock(),id,key);
        append(row.session_id,id,'result',{key,...(handle?{evidence_id:handle}:{value})});
      });onWrite('result',key);return value;
    }
    function read(saved){
      restoreClock(saved);
      if(saved.status==='pending')throw new ReplayStopped(`Interrupted ${saved.kind} at ${saved.key}; completion is unknown and it was not re-run`);
      if(saved.status==='error')throw new ReplayStopped(saved.error,'failed');
      if(!saved.evidence_id)return JSON.parse(saved.value);
      try{return evidence.get(saved.evidence_id).payload}catch{throw new ReplayStopped(`Saved evidence is unavailable at ${saved.key}`,'blocked');}
    }
    async function call(kind,input,run,{key=next(kind),tool=false,prepared=false}={}){
      const old=prepared?null:intent(key,kind,input);if(old)return read(old);
      try{return complete(key,await scope.run(key,run),{tool});}catch(error){
        if(error instanceof ReplayStopped)throw error;
        // Even a thrown source call may have completed an outside action. Never retry it automatically.
        transaction(()=>{db.prepare("UPDATE session_steps SET status='error',error=? WHERE turn_id=? AND key=? AND status='pending'").run(String(error.message),id,key);append(row.session_id,id,'error',{key,error:String(error.message)});});
        throw error;
      }
    }
    function value(key,make){const old=intent(key,'value',null);return old?read(old):complete(key,make());}
    async function* batch(items,run){
      const group=next('batch');
      const saved=items.map((item,i)=>({item,key:`${group}:${i}`,old:intent(`${group}:${i}`,'tool',item)}));
      // Do not start any new I/O if an earlier intent has an unknown outcome.
      for(const s of saved)if(s.old&&s.old.status!=='done')read(s.old);
      for(const s of saved.filter(s=>s.old).sort((a,b)=>a.old.rank-b.old.rank))yield {item:s.item,value:read(s.old)};
      const pending=new Map(saved.filter(s=>!s.old).map(s=>[s.key,call('tool',s.item,()=>run(s.item),{key:s.key,tool:true,prepared:true}).then(value=>({s,value}))]));
      while(pending.size){const {s,value}=await Promise.race(pending.values());pending.delete(s.key);yield {item:s.item,value};}
    }
    return {id,sessionId:row.session_id,call,value,batch,nextKey:next,clock,
      pin(snapshot){
        if(!/^[0-9a-f]{64}$/.test(snapshot?.snapshot_id??''))return;
        transaction(()=>{const snapshots=JSON.parse(db.prepare('SELECT snapshots FROM sessions WHERE id=?').get(row.session_id).snapshots);
          if(snapshots.some(s=>s.snapshot_id===snapshot.snapshot_id))return;
          snapshots.push(snapshot);db.prepare('UPDATE sessions SET snapshots=? WHERE id=?').run(json(snapshots),row.session_id);append(row.session_id,id,'snapshot',snapshot);
        });
      },
      modelRecords:()=>db.prepare("SELECT value FROM session_steps WHERE turn_id=? AND kind LIKE 'model:%' AND status='done' ORDER BY rank").all(id).flatMap(r=>JSON.parse(r.value).records??[]),
      idFor:()=>value(next('id'),randomUUID),
      event:event=>recordEvent(id,event,seenEvents),
      finish:(status,error)=>finish(id,status,error),
      memory(memory){let index=0;return new Proxy(memory,{get(target,name){if(name!=='append'){const v=Reflect.get(target,name);return typeof v==='function'?v.bind(target):v;}return items=>items.flatMap(item=>{const key=`session:${id}:${index++}`,existing=target.db.prepare('SELECT i FROM keys WHERE key=?').get(key);if(existing)return [existing.i];return target.append([{...item,key}]);});}});},
    };
  }
  return {enqueue,get,begin,finish,writeback,recordEvent,
    forMessage:(sessionId,messageId)=>get(hash([sessionId,messageId])),
    state:(id,sessionId)=>{const r=db.prepare('SELECT t.session_id,t.status,t.error,i.message_key,w.id writeback_id FROM session_turns t JOIN inbox i ON i.id=t.inbox_id LEFT JOIN session_writebacks w ON w.turn_id=t.id WHERE t.id=? AND t.session_id=?').get(id,sessionId);return r?{turn_id:id,message_id:r.message_key,status:r.status,writeback_id:r.writeback_id,...(r.error?{error:r.error.slice(0,300)}:{})}:null;},
    recordEngineeringWriteback:({session,status='checkpointed',stopReason='checkpointed',referenceIds=[],proposals=[],noOutputReason=null})=>{if(session.kind==='research_turn')throw Error('Research receipts are committed only with session finalization');if(!referenceIds.length&&!proposals.length&&!noOutputReason?.detail?.trim())throw Error('Engineering write-back needs an output or an explicit reason');const receipt=createWriteback({session,status,stopReason,referenceIds,proposals,noOutputReason,evidence,resolveProposal,createdAt:Math.floor(now()/1000)});transaction(()=>saveWriteback(receipt));return receipt;},
    children:parentId=>db.prepare('SELECT id FROM session_turns WHERE parent_turn_id IS NOT NULL AND (? IS NULL OR parent_turn_id=?) ORDER BY rowid').all(parentId??null,parentId??null).map(r=>get(r.id)),
    childForTask:taskId=>{const row=db.prepare('SELECT id FROM session_turns WHERE task_id=? AND parent_turn_id IS NOT NULL').get(taskId);return row?get(row.id):null;},
    result:(id,key)=>{const r=db.prepare("SELECT value,evidence_id FROM session_steps WHERE turn_id=? AND key=? AND status='done'").get(id,key);return r?(r.evidence_id?evidence.get(r.evidence_id).payload:JSON.parse(r.value)):null;},
    usageRows:id=>{const turns=db.prepare('WITH RECURSIVE related(id) AS (SELECT id FROM session_turns WHERE id=? UNION ALL SELECT t.id FROM session_turns t JOIN related r ON t.parent_turn_id=r.id) SELECT t.id,t.status,t.parent_turn_id,t.task_id FROM session_turns t JOIN related r ON r.id=t.id').all(id);return {turns,steps:turns.flatMap(t=>db.prepare("SELECT turn_id,key,status,value FROM session_steps WHERE turn_id=? AND kind LIKE 'model:%' ORDER BY rank").all(t.id))};},
    latest:sessionId=>{const r=db.prepare('SELECT id FROM session_turns WHERE session_id=? ORDER BY rowid DESC LIMIT 1').get(sessionId);return r?get(r.id):null;},
    pending:()=>db.prepare("SELECT id FROM session_turns WHERE status IN ('queued','running') ORDER BY rowid").all().map(r=>get(r.id)),
    events,
    references:()=>db.prepare('SELECT turn_id,key,evidence_id FROM session_steps WHERE evidence_id IS NOT NULL').all(),
    close:()=>db.close()};
}
