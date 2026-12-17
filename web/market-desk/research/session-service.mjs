// The existing server owns this inbox pump. No worker service or replay runtime.
import {EventEmitter} from 'node:events';
import {randomUUID} from 'node:crypto';
import {ReplayStopped} from '../../research/memory/session-journal.mjs';
import {completionEnvelope} from '../../research/memory/writeback.mjs';
const wire=record=>({...record.event,event_cursor:record.i});

class SessionResponse extends EventEmitter {
  constructor(journal,send){super();this.journal=journal;this.send=send;this.headersSent=false;this.writableEnded=false;this.statusCode=200;this.buffer='';this.failure=null;}
  setHeader(){}
  writeHead(code){this.headersSent=true;this.statusCode=code;return this;}
  write(text){
    this.buffer+=String(text);
    let end;while((end=this.buffer.indexOf('\n'))>=0){const line=this.buffer.slice(0,end);this.buffer=this.buffer.slice(end+1);if(!line.trim())continue;
      let event=JSON.parse(line);if(typeof event.error==='string'&&!event.type)event={type:'error',text:event.error};if(event.error||event.type==='error')this.failure=String(event.error||event.text||'Research failed');if(event.type==='answer')this.failure=null;
      if(event.type==='done')continue; // Completion is sent only after the write-back and final status commit.
      if(!['provider_delta','answer_preview','visual_preview','preview_clear'].includes(event.type)&&!(event.type==='ui_spec'&&event.partial)&&!(event.type==='tool_progress'&&event.status==='running'))event=wire(this.journal.event(event));
      this.send(event);
    }return true;
  }
  end(text=''){if(text)this.write(text);if(this.buffer.trim()){this.write('\n');}this.writableEnded=true;return this;}
}

export function createSessionService({store,identity,run,limit=4,canRun=()=>true,onError=()=>{},onIdle=()=>{}}){
  const active=new Map(),responses=new Map(),cancelled=new Set(),sessions=new Set(),subscribers=new Map();let closed=false,scheduled=false;
  const send=(id,event)=>{for(const res of subscribers.get(id)??[])if(!res.destroyed&&!res.writableEnded){try{res.write(JSON.stringify(event)+'\n');}catch{/* A closed browser does not cancel its durable turn. */}}};
  function schedule(){if(closed||scheduled)return;scheduled=true;setImmediate(()=>{scheduled=false;pump();});}
  function pump(){
    if(closed)return;
    for(const row of store.pending()){
      if(active.size>=limit)break;
      if(active.has(row.id)||sessions.has(row.session_id)||!canRun(row))continue;
      launch(row);
    }
  }
  function launch(row){
      if(active.has(row.id))return active.get(row.id);
      if(!['queued','running'].includes(row.status))return Promise.resolve(row);
      if(!canRun(row))return Promise.reject(Error('Session is waiting for its task slot'));
      if(sessions.has(row.session_id))return Promise.reject(Error('Session already has a running turn'));
      sessions.add(row.session_id);
      const work=Promise.resolve().then(async()=>{
        try{
          if(!['queued','running'].includes(store.get(row.id)?.status))return;
          const journal=store.begin(row.id,identity()),res=new SessionResponse(journal,event=>send(row.id,event));
          responses.set(row.id,res);
          await run(row.body,res,journal);
          if(!res.writableEnded)throw Error('Session driver returned without ending its response');
          const requested=cancelled.has(row.id)?'cancelled':res.failure||res.statusCode>=400?'failed':'finished';
          const receipt=journal.finish(requested,res.failure);
          if(receipt.status!==requested)send(row.id,{type:'error',text:'The answer could not be written back with verified output references.',status:receipt.status});
          send(row.id,wire(journal.event(completionEnvelope(receipt))));
        }catch(error){
          const status=error instanceof ReplayStopped?error.status:'failed';
          const receipt=store.finish(row.id,status,String(error.message));
          send(row.id,wire(store.recordEvent(row.id,{type:'error',text:String(error.message).slice(0,300),status})));if(receipt)send(row.id,wire(store.recordEvent(row.id,completionEnvelope(receipt))));onError(error,row);
        }finally{
          for(const res of subscribers.get(row.id)??[])if(!res.writableEnded)res.end();
          subscribers.delete(row.id);active.delete(row.id);responses.delete(row.id);cancelled.delete(row.id);sessions.delete(row.session_id);if(!closed)onIdle(row.session_id);schedule();
        }
      }).then(()=>store.get(row.id));active.set(row.id,work);return work;
  }
  function submit(body,res){
    if(closed)throw Error('Research is stopping');
    if(body.session_type!==undefined||body.parent_turn_id!==undefined)throw Error('Child sessions are created only by the task registry');
    if(!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(body.thread_id??''))throw Error('Invalid conversation ID');
    const messageId=body.message_id??randomUUID();
    // Transport ids are excluded from the message body so retries compare the exact research request.
    const {message_id:ignored,...request}=body;
    const row=store.enqueue({sessionId:body.thread_id,messageId,body:request,identity:identity()});
    if(res)attach(row.id,body.thread_id,res);schedule();return row.id;
  }
  function attach(id,sessionId,res,after=0){
    const row=store.get(id);if(!row||row.session_id!==sessionId)throw Error('Session turn not found');
    if(!Number.isSafeInteger(after)||after<0)throw Error('Invalid session event cursor');
    res.writeHead(200,{'Content-Type':'application/x-ndjson; charset=utf-8'});
    res.write(JSON.stringify({type:'session',turn_id:id,message_id:row.message_key,status:row.status})+'\n');
    const saved=store.events(id),completion=saved.findLast(r=>r.event.type==='done');
    for(const record of saved)if(record.i>after&&record.event.type!=='done')res.write(JSON.stringify(wire(record))+'\n');
    if(!['queued','running'].includes(row.status)){
      if(row.status!=='finished'&&!saved.some(r=>r.event.type==='error'))res.write(JSON.stringify({type:'error',text:row.error||row.status,status:row.status})+'\n');
      if(completion)res.write(JSON.stringify(wire(completion))+'\n');
      else{const receipt=store.writeback(id);if(receipt)res.write(JSON.stringify(completionEnvelope(receipt))+'\n');else res.write(JSON.stringify({type:'legacy_writeback',status:'not_recorded',text:'This historical turn predates typed write-back receipts.'})+'\n');}
      res.end();return;
    }
    const listeners=subscribers.get(id)??new Set();listeners.add(res);subscribers.set(id,listeners);res.once('close',()=>listeners.delete(res));
  }
  function cancel(id,sessionId){
    const row=store.get(id);if(!row||row.session_id!==sessionId)throw Error('Session turn not found');
    if(!['queued','running'].includes(row.status))return {status:row.status};
    cancelled.add(id);const res=responses.get(id);
    if(res)res.emit('close');else{
      const receipt=store.finish(id,'cancelled','Stopped by the user');if(receipt)send(id,wire(store.recordEvent(id,completionEnvelope(receipt))));
      for(const client of subscribers.get(id)??[])if(!client.writableEnded)client.end();subscribers.delete(id);
      cancelled.delete(id);
    }
    return {status:'cancelled'};
  }
  return {submit,attach,cancel,execute:id=>{const row=store.get(id);if(!row)throw Error('Session turn not found');return launch(row);},start:schedule,active:()=>active.size,hasSession:id=>sessions.has(id),
    async close(){closed=true;await Promise.allSettled(active.values());store.close();}};
}
