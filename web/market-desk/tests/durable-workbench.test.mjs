import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createChatMemory} from '../research/chat-memory.mjs';
import {createInteractiveWorkbench} from '../research/interactive-workbench.mjs';
import {createDurableWorkbench} from '../research/durable-workbench.mjs';
import {createEvidenceStore} from '../../research/core/evidence-store.mjs';

const thread='c1504cdd-152e-4544-90ef-fad4f0fc516a',modelCall=async()=>({content:'summary'});
test('all three studies reopen from the server with exact evidence, edited position and forecast settings',async t=>{
 const home=mkdtempSync(join(tmpdir(),'durable-studies-'));t.after(()=>rmSync(home,{recursive:true,force:true}));
 let evidence=createEvidenceStore({home}),chatMemory=createChatMemory({home,modelCall,evidence});
 const rows=[
  {name:'options_payoff',args:{quantity:2},payload:{kind:'options_payoff',source:'Fixture marks',observed_at:1794700000,net_premium:20,legs:[{quantity:2}]}},
  {name:'get_funding',args:{venue:'bybit',symbol:'BTC',period_hours:168},payload:{kind:'perp_funding',source:'Bybit fixture',coverage:{requested_from:1794100000,last_payment:1794700000},interval_hours:8,history:[{time:1794700000,rate:0.0001}]}},
  {name:'get_volatility',args:{ticker:'NVDA'},payload:{kind:'vlab_volatility',source:'V-Lab fixture',verified:false,forecast:{horizon_days:[1,22],vol:[0.4,0.3]}}},
 ];
 const handles=rows.map(row=>evidence.put({tool:row.name,args:row.args,payload:row.payload,threadId:thread}));
 const memory=chatMemory.open(thread);memory.append([{kind:'user',text:'Price my position, compare funding and study NVDA risk'},...rows.map(row=>({kind:'tool',text:JSON.stringify(row)})),{kind:'talk',text:'Original explanation.'}]);
 const tools=[{name:'options_payoff',inputSchema:{type:'object',properties:{quantity:{type:'number'}},required:['quantity']},handler:async args=>({...rows[0].payload,net_premium:args.quantity*10,legs:[{quantity:args.quantity}]})}];
 const activeIds=new Set(),run=createDurableWorkbench({run:createInteractiveWorkbench({tools,evidence}),chatMemory,evidence,activeIds});
 const edited=await run({action:'run',thread_id:thread,evidence_id:handles[0],args:{quantity:3}});assert.equal(edited.journaled,true);
 await run({action:'save_scenario',thread_id:thread,evidence_id:handles[2],scenario:{kind:'volatility_forecast',horizon:22,price:150}});
 await assert.rejects(run({action:'save_scenario',thread_id:thread,evidence_id:handles[2],scenario:{kind:'volatility_forecast',horizon:23,price:150}}),/not in the saved forecast/);
 activeIds.add(thread);await assert.rejects(run({action:'run',thread_id:thread,evidence_id:edited.evidence_id,args:{quantity:4}}),/Wait/);activeIds.clear();
 await memory.settle();chatMemory.close();evidence.close();
 // New process-equivalent stores, no browser storage, no provider/market readers.
 evidence=createEvidenceStore({home});chatMemory=createChatMemory({home,modelCall:async()=>{throw Error('offline')},evidence});t.after(()=>{chatMemory.close();evidence.close()});
 const restored=chatMemory.list();assert.deepEqual(restored.errors,[]);const events=restored.threads[0].turns[0].events;
 assert.equal(events.find(e=>e.evidence_id===handles[0]).superseded_by,edited.evidence_id);
 const position=events.find(e=>e.evidence_id===edited.evidence_id);assert.deepEqual(position.args,{quantity:3});assert.equal(position.data.net_premium,30);assert.equal(position.workbench,true);
 assert.deepEqual(events.find(e=>e.evidence_id===handles[1]).data,rows[1].payload);
 const vol=events.find(e=>e.evidence_id===handles[2]);assert.equal(vol.data.verified,false);assert.deepEqual(vol.scenario,{kind:'volatility_forecast',horizon:22,price:150});
 assert.equal(events.find(e=>e.type==='answer').workbench_original,true);
 assert.match(chatMemory.open(thread).render(),/quantity.*3/,'next model context retains the recalculation');
 const rerun=createDurableWorkbench({run:createInteractiveWorkbench({tools,evidence}),chatMemory,evidence});
 const back=await rerun({action:'run',thread_id:thread,evidence_id:edited.evidence_id,args:{quantity:2}});
 assert.equal(back.evidence_id,handles[0],'returning to the old inputs reuses immutable evidence');
 let visible=chatMemory.list().threads[0].turns[0].events.filter(e=>e.name==='options_payoff'&&!e.superseded_by);
 assert.equal(visible.length,1,'only the latest occurrence is visible even when its content handle recurs');assert.equal(visible[0].data.legs[0].quantity,2);
 await rerun({action:'run',thread_id:thread,evidence_id:back.evidence_id,args:{quantity:2}});
 visible=chatMemory.list().threads[0].turns[0].events.filter(e=>e.name==='options_payoff'&&!e.superseded_by);assert.equal(visible.length,1,'identical reruns never supersede themselves');

});

test('reopening rechecks old missing-venue notices against retained code-call receipts',async t=>{
 const home=mkdtempSync(join(tmpdir(),'coverage-reopen-'));t.after(()=>rmSync(home,{recursive:true,force:true}));const evidence=createEvidenceStore({home}),chatMemory=createChatMemory({home,modelCall,evidence});t.after(()=>{chatMemory.close();evidence.close()});
 const receipts=['hyperliquid','bybit','binance'].map(venue=>{const args={venue,symbol:'BTC'};return {ok:true,tool:'get_funding',args,evidence_id:evidence.put({tool:'get_funding',args,payload:{kind:'perp_funding',venue}})}});
 const payload={kind:'code_run',ok:true,receipts},args={code:'return await tools.get_funding(...)'};evidence.put({tool:'run_code',args,payload});
 const memory=chatMemory.open(thread);memory.append([{kind:'user',text:'Compare Hyperliquid, Bybit and Binance funding'},{kind:'tool',text:JSON.stringify({name:'run_code',args,payload})},{kind:'talk',text:'Native histories retained.'},{kind:'tool',text:JSON.stringify({name:'turn_remainder',args:{},payload:{status:'incomplete',held:[],missing:receipts.map((_,i)=>({venue:['hyperliquid','bybit','binance'][i]}))}})}]);
 assert.equal(chatMemory.list().threads[0].turns[0].events.some(e=>e.name==='turn_remainder'),false,'the historical log stays intact but a disproven notice is not rendered');
});
