import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
import {gzipSync} from 'node:zlib';
import {researchTools} from '../research-mcp.mjs';
import {GROUPS} from '../../research/core/tool-map.mjs';

test('maker tool binds wallet joins to classified shard hashes',async t=>{
  const home=await mkdtemp(join(tmpdir(),'hip4-maker-tool-'));t.after(()=>rm(home,{recursive:true,force:true}));
  const shard=join(home,'shard'),reader=join(home,'reader.mjs'),recording=join(home,'recording.jsonl'),market={id:1,coin:'#10',expiry:5000};
  await writeFile(shard,'fixture');const hash=createHash('sha256').update('fixture').digest('hex');
  await writeFile(reader,`export async function asyncBufferFromFile(){return {}};export async function parquetReadObjects(){return [{coin:'#10',timestamp:new Date(2000),dir:'Buy',crossed:true,tid:'1',address:'private-wallet'}]}`);
  const records=[{type:'start',time:1000,requestedStart:1000,source:'0xArchive',market,archiveTradeClassification:'direction-v1',archiveTradeClassificationEvidence:{revision:'a'.repeat(40),shards:[{sha256:hash}],source_trade_identities_missing_from_recording:0}},{type:'book',time:1500,market,book:{bid:.4,ask:.6}},{type:'trade',time:2000,market,trade:{time:2000,id:'1',side:'B',price:.7,size:3}},{type:'settlement',time:5000,market,fraction:1}];
  await writeFile(recording,records.map(JSON.stringify).join('\n'));
  const tool=researchTools({}, {hip4WalletMakerRecording:recording,hip4WalletMakerShards:[shard],hip4WalletReader:reader}).find(x=>x.name==='research_hip4_wallet_maker');
  assert.ok(tool&&GROUPS.find(g=>g.id==='hip4').tools.includes(tool.name));assert.equal('recording' in tool.inputSchema.properties,false);
  const args={split:1800,dataLatencyMs:100,orderLatencyMs:100,signalTtlMs:1000,feeBps:10};const result=await tool.handler(args);
  assert.equal(result.coverage.joined_trades,1);assert.equal(JSON.stringify(result).includes('private-wallet'),false);
  records.splice(2,0,{type:'book',time:1900,market,book:{bid:.4,ask:.6}});await writeFile(recording,records.map(JSON.stringify).join('\n'));
  await assert.rejects(tool.handler({...args,sensitivity:true}),/requires displayed size/);
  records[2].levels=[[{px:'.4',sz:'10'}],[{px:'.6',sz:'10'}]];await writeFile(recording,records.map(JSON.stringify).join('\n'));
  const sensitivity=await tool.handler({...args,sensitivity:true});assert.equal(sensitivity.sensitivity.scenarios.length,3);assert.equal(sensitivity.coverage.holdout_without_fresh_book_ms,100);
  await writeFile(shard,'changed');await assert.rejects(tool.handler(args),/Shard hashes do not match/);
  await writeFile(shard,'fixture');records.push({type:'disconnect',time:3000,market});await writeFile(recording,records.map(JSON.stringify).join('\n'));
  await assert.rejects(tool.handler(args),/contains a disconnect/);
});

test('a single-side L4 reconstruction cannot establish the merged HIP-4 book or queue',async t=>{
  const home=await mkdtemp(join(tmpdir(),'hip4-l4-tool-'));t.after(()=>rm(home,{recursive:true,force:true}));
  const shard=join(home,'shard'),reader=join(home,'reader.mjs'),recording=join(home,'recording.jsonl'),market={id:1,coin:'#10',expiry:20000};
  await writeFile(shard,'fixture');const hash=createHash('sha256').update('fixture').digest('hex');
  await writeFile(reader,`export async function asyncBufferFromFile(){return {}};export async function parquetReadObjects(){return [{coin:'#10',timestamp:new Date(11000),dir:'Buy',crossed:true,tid:'1',address:'private-wallet'}]}`);
  const book=(time,bidSize,askSize)=>({type:'book',time,market,book:{bid:.4,ask:.6},levels:[[{px:'.4',sz:String(bidSize)}],[{px:'.6',sz:String(askSize)}]]});
  const records=[{type:'start',time:1000,requestedStart:1000,source:'0xArchive',market,archiveTradeClassification:'direction-v1',archiveTradeClassificationEvidence:{revision:'a'.repeat(40),shards:[{sha256:hash}],source_trade_identities_missing_from_recording:0}},book(2000,10,10),{type:'trade',time:11000,market,trade:{time:11000,id:'1',side:'B',price:.7,size:4}},book(18000,10,3),{type:'settlement',time:20000,market,fraction:1}];
  await writeFile(recording,records.map(JSON.stringify).join('\n'));
  const snap=(time,size,block)=>({coin:'#10',timestamp:new Date(time).toISOString(),last_block_number:block,bid_count:1,ask_count:1,bids:[{oid:9876543210,side:'B',price:.4,size:10}],asks:[{oid:9876543211,side:'A',price:.6,size}]});
  const data={gap:{id:1,start:2000,end:18000,market},start:snap(2000,10,1),end:snap(18000,3,2),diffs:[{timestamp:9000,block_number:2,seq:1,oid:9876543211,side:'A',price:.6,diff_type:'update',new_size:3}]};
  await writeFile(join(home,'l4-orderdata-1-2000.json.gz'),gzipSync(JSON.stringify(data)));
  const tool=researchTools({}, {hip4WalletMakerRecording:recording,hip4WalletMakerShards:[shard],hip4WalletReader:reader,hip4WalletL4Directory:home}).find(x=>x.name==='research_hip4_wallet_maker');
  const result=await tool.handler({split:5000,dataLatencyMs:0,orderLatencyMs:0,signalTtlMs:1000,feeBps:0,sensitivity:true,backfill:true});
  assert.equal(result.sensitivity.l4_order_queue.status,'unavailable');assert.equal('baseline' in result.sensitivity.l4_order_queue,false);assert.equal(result.coverage.reconstructed_books,0);assert.equal(result.coverage.single_side_l4_intervals,1);assert.equal(JSON.stringify(result).includes('9876543210'),false);
  await rm(join(home,'l4-orderdata-1-2000.json.gz'));const noL4=await tool.handler({split:5000,dataLatencyMs:0,orderLatencyMs:0,signalTtlMs:1000,feeBps:0,sensitivity:true,backfill:true});
  assert.equal(noL4.sensitivity.l4_order_queue.status,'unavailable');assert.equal('baseline' in noL4.sensitivity.l4_order_queue,false);
});
