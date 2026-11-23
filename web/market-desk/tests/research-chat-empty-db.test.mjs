import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {createChatMemory} from '../research/chat-memory.mjs';

test('empty database does not hide real chats or suppress errors for unsupported stores', t => {
  const home=mkdtempSync(join(tmpdir(),'chat-empty-'));
  t.after(()=>rmSync(home,{recursive:true,force:true}));
  const store=createChatMemory({home,modelCall:async()=>({content:'summary'})});
  t.after(()=>store.close());
  const good='c407a306-cb3d-4726-bc7c-6572bb8b37cf', empty='a407a306-cb3d-4726-bc7c-6572bb8b37cf', unsupported='b407a306-cb3d-4726-bc7c-6572bb8b37cf', corrupt='d407a306-cb3d-4726-bc7c-6572bb8b37cf';
  store.open(good).append([{kind:'user',text:'Keep this conversation'},{kind:'talk',text:'Saved.'}]);
  const path=id=>join(home,'research-chats',`${id}.sqlite`);
  new DatabaseSync(path(empty)).close();
  const other=new DatabaseSync(path(unsupported));other.exec('CREATE TABLE unrelated (value TEXT)');other.close();
  writeFileSync(path(corrupt),'not a sqlite database');
  const original=readFileSync(path(empty)), corruptOriginal=readFileSync(path(corrupt));
  const result=store.list();
  assert.ok(result.threads.some(thread=>thread.id===good&&thread.turns[0].question==='Keep this conversation'));
  assert.deepEqual(new Set(result.errors),new Set([`${unsupported}.sqlite`,`${corrupt}.sqlite`]),'unsupported and corrupt stores remain visible as errors');
  assert.deepEqual(readFileSync(path(corrupt)),corruptOriginal,'corrupt file remains untouched for recovery');
  assert.deepEqual(readFileSync(path(empty)),original,'empty database is retained without modifying its bytes');
});
