import test from 'node:test';
import assert from 'node:assert/strict';
import {runAgentTurn} from '../core/local-research-agent.mjs';

test('wallet-aware maker replay is available through the HIP-4 group and executes its handler', async () => {
  let calls = 0, loaded = false, ran = false;
  const events = [];
  const maker = {name:'research_hip4_wallet_maker',description:'Compare a wallet-aware maker replay.',inputSchema:{type:'object',properties:{}},handler:()=>{ran=true;return {baseline:{fills:2},wallet_aware:{fills:1}}}};
  const pine = {name:'replay_pinechart_maker',description:'Replay a Pinechart catalog recording.',inputSchema:{type:'object',properties:{}},handler:()=>{throw new Error('Wrong replay')}};
  await runAgentTurn({question:'Run the wallet-aware HIP-4 maker replay',tools:[maker,pine],repair:false,emit:event=>events.push(event),modelCall:async({messages,tools})=>{
    calls++;
    const names=tools.map(t=>t.function.name);
    if(!names.includes(maker.name)&&!loaded){loaded=true;return {tool_calls:[{function:{name:'load_tools',arguments:{groups:['hip4'],why:'wallet-aware maker replay'}}}]};}
    if(!ran){assert.ok(names.includes(maker.name),'the loaded HIP-4 group advertises the wallet-aware replay');return {tool_calls:[{function:{name:maker.name,arguments:{}}}]};}
    return {content:'Replay complete.'};
  }});
  assert.ok(calls>=2);
  assert.equal(ran,true,'the agent dispatches to the supplied wallet-aware handler');
  assert.ok(events.some(event=>event.type==='tool_progress'&&event.tool===maker.name&&event.status==='completed'));
});


test('wallet-aware research guidance distinguishes the dedicated replay from the catalog', async () => {
  const tools=[{name:'research_hip4_wallet_maker',description:'Replay',inputSchema:{type:'object',properties:{}},handler:()=>({})},{name:'replay_pinechart_maker',description:'Catalog replay',inputSchema:{type:'object',properties:{}},handler:()=>({})}];
  await runAgentTurn({question:'How should I run a wallet-aware maker replay?',tools,repair:false,emit:()=>{},modelCall:async({messages})=>{
    assert.match(messages[0].content,/wallet-aware[\s\S]*research_hip4_wallet_maker/i);
    assert.match(messages[0].content,/do not use the separate Pinechart recording catalog/i);
    return {content:'Use the wallet-aware replay.'};
  }});
});
