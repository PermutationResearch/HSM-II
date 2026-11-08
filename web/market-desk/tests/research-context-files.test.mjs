import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createResearchContextFiles} from '../research/research-context-files.mjs';

test('read-only paths project only the current chat and current monitor summaries',()=>{
 const memory={log:[{i:0,kind:'user',date:'2026-01-01',text:'private question'},{i:1,kind:'tool',date:'2026-01-01',text:JSON.stringify({name:'search_polymarket',payload:{secret:'raw payload'}})},{i:2,kind:'tool',date:'2026-01-02',text:'invalid'}]};
 const view=createResearchContextFiles({threadId:'thread-a',memory,monitorStatus:()=>[{product:'trenches',checked_at:100,status:'ok',stale:false,report:{private:'details'}}],now:()=>200});
 const listing=view({action:'list',path:'/'});assert.deepEqual(listing.entries.map(e=>e.path),['/logs','/state']);
 const log=view({action:'read',path:'/logs/current.json',limit:1});assert.equal(log.conversation_id,'thread-a');assert.equal(log.entries[0].tool,'search_polymarket');assert.ok(!JSON.stringify(log.entries).includes('raw payload'));assert.equal(log.next_offset,1);
 const state=view({action:'read',path:'/state/research-monitor.json'});assert.equal(state.source,'local research monitor store');assert.equal(state.observed_at,200);assert.equal(state.products[0].checked_at,100);assert.ok(!JSON.stringify(state).includes('details'));
 assert.throws(()=>view({action:'read',path:'/state/../logs/current.json'}),/not found/i);
 assert.throws(()=>view({action:'write',path:'/state/research-monitor.json'}),/read.only/i);
 assert.throws(()=>view({action:'read',path:'/logs/current.json',limit:51}),/limit/i);
});
