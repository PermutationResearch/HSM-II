import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
import {researchTools} from '../research-mcp.mjs';
import {GROUPS,mapText} from '../../research/core/tool-map.mjs';

test('chat selects only configured markets and verifies the recording contract',async t=>{
 const home=await mkdtemp(join(tmpdir(),'hip4-select-'));t.after(()=>rm(home,{recursive:true,force:true}));
 const shard=join(home,'shard'),reader=join(home,'reader.mjs'),recording=join(home,'recording.jsonl'),catalog=join(home,'catalog.json'),market={id:1,coin:'#10',expiry:5000};
 await writeFile(shard,'fixture');const hash=createHash('sha256').update('fixture').digest('hex');
 await writeFile(reader,`export async function asyncBufferFromFile(){return {}};export async function parquetReadObjects(){return [{coin:'#10',timestamp:new Date(2000),dir:'Buy',crossed:true,tid:'1',address:'private-wallet'}]}`);
 const records=[{type:'start',time:1000,requestedStart:1000,source:'0xArchive',market,archiveTradeClassification:'direction-v1',archiveTradeClassificationEvidence:{revision:'a'.repeat(40),shards:[{sha256:hash}],source_trade_identities_missing_from_recording:0}},{type:'book',time:1500,market,book:{bid:.4,ask:.6}},{type:'trade',time:2000,market,trade:{time:2000,id:'1',side:'B',price:.7,size:3}},{type:'settlement',time:5000,market,fraction:1}];
 await writeFile(recording,records.map(JSON.stringify).join('\n'));
 const entry={coin:'#10',label:'Fixture',split:1800,recording,shards:[shard]};await writeFile(catalog,JSON.stringify({schema:'hip4-wallet-maker-catalog/v1',markets:[entry]}));
 const tools=researchTools({}, {hip4WalletMakerCatalog:catalog,hip4WalletReader:reader}),listing=tools.find(x=>x.name==='list_hip4_wallet_maker_markets'),replay=tools.find(x=>x.name==='research_hip4_wallet_maker');
 assert.ok(GROUPS.find(g=>g.id==='catalog').tools.includes(listing.name));assert.match(mapText([listing.name]),/Key: list_hip4_wallet_maker_markets/);
 assert.deepEqual(listing.handler().markets,[{coin:'#10',label:'Fixture',suggested_split:1800}]);assert.equal(JSON.stringify(listing.handler()).includes(home),false);
 const args={market:'#10',split:1800,dataLatencyMs:100,orderLatencyMs:100,signalTtlMs:1000,feeBps:10};assert.equal((await replay.handler(args)).provenance.coin,'#10');
 await assert.rejects(replay.handler({...args,market:'#11'}),/not in the configured/);
 await writeFile(catalog,JSON.stringify({schema:'hip4-wallet-maker-catalog/v1',markets:[{...entry,coin:'#11'}]}));await assert.rejects(replay.handler({...args,market:'#11'}),/does not match/);
});

test('the research agent can invoke the market list as a read tool',async()=>{
 const {runAgentTurn}=await import('../../research/core/local-research-agent.mjs');let calls=0,steps=0;
 const tool={name:'list_hip4_wallet_maker_markets',description:'List markets.',inputSchema:{type:'object',properties:{}},handler:()=>{calls++;return {markets:[]}}};
 await runAgentTurn({question:'List the HIP-4 wallet maker markets',tools:[tool],toolMap:false,emit:()=>{},modelCall:async()=>++steps===1?{tool_calls:[{function:{name:tool.name,arguments:{}}}]}:{content:'Done.'}});
 assert.equal(calls,1,'the agent should execute the registered market-list tool');
});

test('a listed market identifier can be cited in the chat answer',async()=>{
 const {runAgentTurn}=await import('../../research/core/local-research-agent.mjs');let steps=0,answer='';
 const tool={name:'list_hip4_wallet_maker_markets',description:'List markets.',inputSchema:{type:'object',properties:{}},handler:()=>({markets:[{coin:'#109970',suggested_split:1800}]})};
 await runAgentTurn({question:'List the markets',tools:[tool],toolMap:false,emit:e=>{if(e.type==='answer')answer+=e.text},modelCall:async({messages})=>{if(++steps===1)return {tool_calls:[{function:{name:tool.name,arguments:{}}}]};const result=JSON.parse(messages.findLast(m=>m.role==='tool').content);const ref=result.numeric_references?.find(r=>r.path==='markets[0].coin');return {content:ref?`Market ${ref.token}.`:'Market unavailable.'}}});
 assert.match(answer,/#109970/);
});
