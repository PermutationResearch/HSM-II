import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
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
