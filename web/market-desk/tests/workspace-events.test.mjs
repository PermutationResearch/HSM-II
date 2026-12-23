import test from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {mkdtempSync,rmSync,watch} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {createWorkspaceEvents} from '../research/workspace-events.mjs';

// Actual SQLite writes, including a second connection, must wake the page. A lost notification fails the test.
test('one file subscription pushes changed desk counts and card versions, without polling or read echoes',async()=>{
 const home=mkdtempSync(join(tmpdir(),'workspace-events-')),db=new DatabaseSync(join(home,'watches.sqlite'));
 db.exec('PRAGMA journal_mode=WAL; CREATE TABLE counts(n INTEGER); INSERT INTO counts VALUES(0)');
 const cardDb=new DatabaseSync(join(home,'research-cards.sqlite'));cardDb.exec('CREATE TABLE cards(id TEXT,version INTEGER); INSERT INTO cards VALUES(\'a\',1)');
 let watchers=0,reads=0;
 const events=createWorkspaceEvents({home,deskState:()=>{reads++;return {active_watches:db.prepare('SELECT n FROM counts').get().n,observed_at:Date.now()}},cards:()=>({cards:cardDb.prepare('SELECT * FROM cards').all()}),watchImpl:(...args)=>{watchers++;return watch(...args)}});
 const server=createServer((req,res)=>events.connect(req,res));await new Promise(r=>server.listen(0,'127.0.0.1',r));
 const controllers=[new AbortController(),new AbortController()],readers=[];let firstListeners;
 async function next(reader,pattern){let text='';while(!pattern.test(text)){const result=await reader.read();assert.ok(!result.done);text+=new TextDecoder().decode(result.value)}return text}
 try{
  for(const controller of controllers){const response=await fetch(`http://127.0.0.1:${server.address().port}/`,{signal:AbortSignal.any([controller.signal,AbortSignal.timeout(5000)])});assert.match(response.headers.get('content-type'),/text\/event-stream/);readers.push(response.body.getReader());await next(readers.at(-1),/: connected/);if(firstListeners===undefined)firstListeners=watchers;else assert.equal(watchers,firstListeners,'tabs share file listeners')}
  assert.ok(watchers>1,'open WAL files have direct listeners');
  const writer=new DatabaseSync(join(home,'watches.sqlite'));writer.exec('UPDATE counts SET n=1');writer.close();
  for(const reader of readers)assert.match(await next(reader,/event: desk-changed/),/data: \{\}/);
  cardDb.exec('UPDATE cards SET version=2');
  for(const reader of readers)assert.match(await next(reader,/event: cards-changed/),/"card_ids":\["a"\]/);
  cardDb.exec('UPDATE cards SET version=2');await new Promise(r=>setTimeout(r,120));
  const beforeIdle=reads;await new Promise(r=>setTimeout(r,120));assert.equal(reads,beforeIdle,'no clock-driven state reads');
  cardDb.exec('DELETE FROM cards');for(const reader of readers)assert.match(await next(reader,/event: cards-changed/),/"card_ids":\["a"\]/);
 }finally{for(const c of controllers)c.abort();events.close();await new Promise(r=>server.close(r));db.close();cardDb.close();rmSync(home,{recursive:true,force:true})}
});
