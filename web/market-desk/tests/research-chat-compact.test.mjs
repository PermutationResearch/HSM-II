import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createChatMemory} from '../research/chat-memory.mjs';

const home=mkdtempSync(join(tmpdir(),'research-compact-'));
const id='c407a306-cb3d-4726-bc7c-6572bb8b37cf';
const modelCall=async()=>({content:'Brief summary.'});
try {
 let store=createChatMemory({home,modelCall}),memory=store.open(id);
 memory.append(Array.from({length:8},(_,i)=>({kind:i%2?'talk':'user',text:`Message ${i}: ${'detail '.repeat(50)}`})));
 await memory.idle();
 const before=memory.snapshot().view.bytes;
 const result=store.compact(id);
 assert.equal(result.before_bytes,before);
 assert.ok(result.after_bytes<before,'completed summary nodes reduce the context view');
 assert.equal(result.provider_compacted,false);
 assert.match(store.readMessage(id,{message_id:0}).text,/Message 0/);
 store.close();store=createChatMemory({home,modelCall});memory=store.open(id);
 assert.equal(memory.snapshot().view.bytes,result.after_bytes,'compacted view survives restart');
 assert.match(store.readMessage(id,{message_id:7}).text,/Message 7/);
 const repeated=store.compact(id);
 assert.ok(repeated.after_bytes<=repeated.before_bytes,'repeated compaction never increases the context view');
 assert.throws(()=>store.compact('c407a306-cb3d-4726-bc7c-6572bb8b37ce'),/not found/i);
 store.close();
} finally {rmSync(home,{recursive:true,force:true});}
