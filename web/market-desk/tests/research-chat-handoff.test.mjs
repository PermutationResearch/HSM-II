import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createChatMemory} from '../research/chat-memory.mjs';

const home=mkdtempSync(join(tmpdir(),'research-handoff-'));
const id='c407a306-cb3d-4726-bc7c-6572bb8b37cf';
const modelCall=async()=>({content:'summary'});
try {
 let store=createChatMemory({home,modelCall});
 store.open(id).append([{kind:'user',text:'Remember the research question.'},{kind:'talk',text:'Check the underlying source.'}]);
 store.close();
 store=createChatMemory({home,modelCall});
 const page=store.recover(id,{start:0,limit:1});
 assert.equal(page.messages.length,1);
 assert.equal(page.messages[0].text,'Remember the research question.');
 assert.equal(page.next,1);
 assert.match(page.notice,/not financial evidence/i);
 assert.equal(store.recover(id,{start:1,limit:1}).next,null);
 const long='A'.repeat(2000)+'research detail beyond the preview';
 store.open(id).append([{kind:'talk',text:long}]);
 const preview=store.recover(id,{start:2,limit:1});
 assert.equal(preview.messages[0].truncated,true);
 assert.equal(preview.messages[0].next_offset,2000);
 const remainder=store.readMessage(id,{message_id:2,offset:2000,limit:100});
 assert.equal(remainder.text,'research detail beyond the preview');
 assert.equal(remainder.next_offset,null);
 assert.throws(()=>store.readMessage(id,{message_id:2,limit:10001}),/limit/i);
 assert.throws(()=>store.readMessage(id,{message_id:9}),/not found/i);
 store.open(id).append([{kind:'talk',text:'A😀B'}]);
 const unicode=store.readMessage(id,{message_id:3,offset:1,limit:1});
 assert.equal(unicode.text,'😀');
 assert.equal(store.readMessage(id,{message_id:3,offset:unicode.next_offset,limit:1}).text,'B');
 assert.throws(()=>store.recover(id,{start:0,limit:51}),/limit/i);
 assert.throws(()=>store.recover('c407a306-cb3d-4726-bc7c-6572bb8b37ce',{}),/not found/i);
 store.close();
} finally {rmSync(home,{recursive:true,force:true});}
