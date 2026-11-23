// The sidebar's chat menu (2026-11-09): a rename and a pin survive a restart in the thread list, and delete moves the
// conversation's files to trash instead of unlinking them.
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync,existsSync,readdirSync,statSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createChatMemory} from '../research/chat-memory.mjs';

const home=mkdtempSync(join(tmpdir(),'research-thread-menu-'));
const a='c407a306-cb3d-4726-bc7c-6572bb8b37cf',b='0c0e51f9-d566-4b3a-baac-b14896529e07';
const modelCall=async()=>({content:'Brief summary.'});
try {
 let store=createChatMemory({home,modelCall});
 for(const [id,question] of [[a,'What is BTC perp funding right now on Hyperliquid and Binance?'],[b,'Show the top Polymarket markets about unemployment']]){const memory=store.open(id);memory.append([{kind:'user',text:question},{kind:'talk',text:'Answer.'}]);await memory.idle()}
 const title=id=>store.list().threads.find(t=>t.id===id);
 assert.equal(title(a).title,'What is BTC perp funding right now on Hyperliqui','without a rename the title is the first question');
 store.rename(a,'  BTC   funding  ');store.setPinned(b,true);
 store.close();store=createChatMemory({home,modelCall});
 assert.deepEqual([title(a).title,title(a).renamed,title(a).pinned],['BTC funding',true,undefined],'a rename is trimmed and survives a restart');
 assert.equal(title(b).pinned,true,'a pin survives a restart');
 assert.equal(statSync(join(home,'research-chats','thread-meta.json')).mode&0o777,0o600,'titles and pins are private');
 store.rename(a,'');store.setPinned(b,false);
 assert.deepEqual([title(a).title,title(a).renamed,title(b).pinned],['What is BTC perp funding right now on Hyperliqui',undefined,undefined],'clearing a rename and unpinning restore the defaults');
 store.rename(a,'Kept until delete');
 const {trashed}=store.remove(a);
 assert.equal(existsSync(join(home,'research-chats',`${a}.sqlite`)),false,'the chat leaves the sidebar');
 assert.ok(readdirSync(join(home,'research-chats','trash')).includes(trashed),'its file is moved to trash, not unlinked');
 assert.deepEqual(store.list().threads.map(t=>t.id),[b],'only the remaining chat is listed');
 assert.throws(()=>store.remove(a),/not found/i,'a deleted chat cannot be deleted twice');
 assert.throws(()=>store.rename('not-an-id','x'),/Invalid conversation ID/,'ids are validated');
 assert.throws(()=>store.setPinned(b,'yes'),/true or false/,'pinned must be a boolean');
 store.close();
} finally {rmSync(home,{recursive:true,force:true});}
