import {test} from 'node:test';import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';import {tmpdir} from 'node:os';import {join} from 'node:path';
import {createLearning} from '../learning/index.mjs';

test('lookup mode removes only automatic episode injection and retains scoped judged retrieval',async t=>{
 const home=mkdtempSync(join(tmpdir(),'episode-context-')),learning=createLearning({home,jobs:{start:()=>null}});
 t.after(()=>{learning.close();rmSync(home,{recursive:true,force:true})});
 await learning.afterTurn({threadId:'earlier',question:'BTC funding?',calls:[{name:'get_funding',args:{symbol:'BTC'}}],outcome:'answered',answer:'Retained funding study.',handles:['ev_1111111111111111']});
 let calls=0;const judge=async(_,rows)=>{calls++;return {admitted:rows,why:'Relevant retained study'}};
 const automatic=await learning.contextFor({question:'BTC funding?',threadId:'new',judge});assert.equal(calls,1);assert.match(automatic.text,/Asset memory from earlier conversations/);
 const before=learning.deskState.text(),lookup=await learning.contextFor({question:'BTC funding?',threadId:'new',judge,episodeMode:'lookup'});
 assert.equal(calls,1);assert.equal(lookup.text,before);assert.deepEqual(lookup.recall.admitted,[]);
 const fetch=learning.tools({question:'BTC funding?',threadId:'new',judge}).find(t=>t.name==='asset_memory');
 const result=await fetch.handler({entity:'BTC'});assert.equal(result.episodes.length,1);assert.equal(calls,2);assert.deepEqual(result.episodes[0].handles,['ev_1111111111111111']);
 assert.equal(learning.episodes.recent().length,1,'the experiment never deletes stored memory');
 await assert.rejects(learning.contextFor({question:'BTC?',episodeMode:'invalid'}),/automatic or lookup/);
});
