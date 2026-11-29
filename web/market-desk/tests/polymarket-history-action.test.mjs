import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createChatMemory} from '../research/chat-memory.mjs';
import {openPolymarketHistory} from '../research/polymarket-history-action.mjs';
import {createEvidenceStore} from '../../research/core/evidence-store.mjs';
const home=mkdtempSync(join(tmpdir(),'poly-history-action-')),thread_id='49e85248-1950-46f7-8f2f-6603bdbe129f';
const memoryStore=createChatMemory({home,modelCall:async()=>({content:'summary'})});
const evidenceStore=createEvidenceStore({home});
try{
 const memory=memoryStore.open(thread_id);memory.append([{kind:'user',text:'Find jobs markets'},{kind:'tool',text:JSON.stringify({name:'search_polymarket',payload:{observed_at:1700000000,events:[{markets:[{question:'Rate falls?',outcomes:[{label:'Yes',token_id:'123'},{label:'No',token_id:'456'}]}]}]}})},{kind:'talk',text:'Here are the markets.'}]);
 const args={chatMemory:memoryStore,evidenceStore,activeChats:new Set(),tool:{handler:async({token_id})=>({kind:'polymarket_history',source:'fixture',token_id,rows:[]})},thread_id,token_id:'123'};
 const result=await openPolymarketHistory(args);assert.equal(result.data.outcome_label,'Yes');assert.equal(result.data.market_question,'Rate falls?');assert.equal(result.data.market_identity_observed_at,1700000000,'identity receipt retains search observation time');assert.equal(memoryStore.list().threads[0].turns.at(-1).events[0].data.outcome_label,'Yes','the new history is journaled');
 await assert.rejects(()=>openPolymarketHistory({...args,token_id:'999'}),/not found/i,'unknown tokens cannot be assigned to a market');
 const prior=memory.log.length;await assert.rejects(()=>openPolymarketHistory({...args,tool:{handler:async()=>{throw Error('provider unavailable')}}}),/provider unavailable/);assert.equal(memory.log.length,prior,'failed lookups do not create false receipts');
 memoryStore.close();const reopened=createChatMemory({home,modelCall:async()=>({content:'summary'})});try{const restored=reopened.list().threads[0].turns.at(-1);assert.equal(restored.events[0].data.token_id,'123','the selected token survives a restart');assert.equal(restored.events[0].data.outcome_label,'Yes','outcome identity survives a restart')}finally{reopened.close()}
 console.log('Polymarket history action: token identity, journal and provider errors passed');
}finally{memoryStore.close();evidenceStore.close();rmSync(home,{recursive:true,force:true})}
