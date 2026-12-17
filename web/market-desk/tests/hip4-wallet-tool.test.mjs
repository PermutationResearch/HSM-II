import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { researchTools } from '../research-mcp.mjs';
import { GROUPS } from '../../research/core/tool-map.mjs';

test('HIP-4 wallet tool uses only configured files and returns a sourced comparison', async t => {
  const home=await mkdtemp(join(tmpdir(),'hip4-wallet-tool-'));
  t.after(()=>rm(home,{recursive:true,force:true}));
  const shard=join(home,'shard'),reader=join(home,'reader.mjs');
  await writeFile(shard,'fixture');
  await writeFile(reader,`export async function asyncBufferFromFile(){return {}}; export async function parquetReadObjects(){return Array.from({length:80},(_,i)=>({market_id:1,coin:'#10',timestamp:new Date(i*120000),dir:'Buy',crossed:true,price:i%2?.4:.6,address:i%2?'a':'b'}))}`);
  const tool=researchTools({}, {hip4WalletShard:shard,hip4WalletReader:reader}).find(x=>x.name==='research_hip4_wallet_signals');
  assert.ok(tool && GROUPS.find(g=>g.id==='hip4').tools.includes(tool.name));
  assert.equal('path' in tool.inputSchema.properties,false);
  const result=await tool.handler({market:1,coin:'#10',revision:'a'.repeat(40),split:40*120000});
  assert.ok(result.holdout.samples>0);
  assert.equal(result.provenance.coin,'#10');
  assert.match(result.note,/not midpoint markouts, order-book fills or maker P&L/);
  assert.equal(JSON.stringify(result).includes('"wallet":"a"'),false);
  await assert.rejects(tool.handler({market:2,coin:'#10',revision:'a'.repeat(40),split:40*120000}),/No eligible taker trades/);
});
