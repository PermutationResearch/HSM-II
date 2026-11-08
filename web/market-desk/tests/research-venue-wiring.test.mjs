import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {runAgentTurn} from '../../research/core/local-research-agent.mjs';
import {createChatMemory} from '../research/chat-memory.mjs';

const payload={kind:'research_run',run_id:'fixture-run',committed:true,receipt_id:'fixture-receipt',comparable:true,reasons:[],citations:[{observed_at_ms:1234567890000}],figures:{mid:42},figures_decimal:{mid:'42'},polymarket:[{outcomes:[{label:'Yes',price:0.4}]}],render:{book:{kind:'backpack_book',symbol:'BTC_USDC_PERP',best_bid:41,best_ask:43,note:'Fixture'}}};
const tool={name:'compare_venue_prices',description:'Fixture',inputSchema:{type:'object',properties:{}},handler:async()=>payload};
const events=[];let round=0,context;
await runAgentTurn({question:'Compare venues; my number is 987654321',tools:[tool],emit:event=>events.push(event),modelCall:async({messages})=>{if(round++===0)return {tool_calls:[{function:{name:'compare_venue_prices',arguments:{}}}]};context=JSON.parse(messages.at(-1).content);return {content:'Here is the comparison.'}}});
assert.ok(events.some(event=>event.type==='book'),'the tool streams the existing book card');assert.ok(events.some(event=>event.type==='run_receipt'&&event.data.committed),'the tool streams its receipt');assert.equal(context.render,undefined,'the model receives a compact envelope');assert.ok(context.numeric_references.some(ref=>ref.path==='figures.mid'),'exact tool figures receive numeric references');assert.ok(context.numeric_references.some(ref=>ref.path==='polymarket[0].outcomes[0].price'),'prediction-market prices in the model envelope receive references');
assert.ok(context.numeric_references.every(ref=>ref.path.startsWith('figures.')||ref.path.startsWith('polymarket[')),'only figures and prediction-market prices become references');assert.ok(context.numeric_references.every(ref=>ref.value!==987654321),'question text cannot become a numeric reference');
const home=mkdtempSync(join(tmpdir(),'research-venue-wiring-'));let memory;
try{const id='d1504cdd-152e-4544-90ef-fad4f0fc516a';memory=createChatMemory({home,modelCall:async()=>({content:'Summary'}),reopenRun:()=>({events:[{type:'run_receipt',data:{run_id:'fixture-run',committed:true,reproduced:true}}]})});memory.open(id).append([{kind:'user',text:'Compare venues'},{kind:'tool',text:JSON.stringify({name:'compare_venue_prices',args:{},payload})},{kind:'talk',text:'Done.'}]);const listed=memory.list();assert.ok(listed.threads[0].turns[0].events.some(event=>event.type==='run_receipt'&&event.data.reproduced===true),'restored research runs use reopened verification');}finally{memory?.close();rmSync(home,{recursive:true,force:true})}
console.log('venue wiring: agent cards, compact context and verified restoration passed');
