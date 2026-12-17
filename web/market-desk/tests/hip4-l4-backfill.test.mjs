import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {gzipSync} from 'node:zlib';
import {backfillL4} from '../research/hip4-l4-backfill.mjs';

test('L4 backfill requires matching endpoint books and reconstructs the ending order state',async t=>{
  const directory=await mkdtemp(join(tmpdir(),'hip4-l4-'));t.after(()=>rm(directory,{recursive:true,force:true}));
  const market={id:1,coin:'#10'},books=[{type:'book',at:1000,bid:.4,bidSize:10,ask:.6,askSize:20},{type:'book',at:16000,bid:.4,bidSize:8,ask:.6,askSize:20}];
  const snap=(at,bidSize,block)=>({coin:'#10',timestamp:new Date(at).toISOString(),last_block_number:block,bid_count:1,ask_count:1,bids:[{oid:1,side:'B',price:.4,size:bidSize}],asks:[{oid:2,side:'A',price:.6,size:20}]});
  const data={gap:{id:1,start:1000,end:16000,market},start:snap(1000,10,1),end:snap(16000,8,2),diffs:[{timestamp:7000,block_number:2,seq:1,oid:1,side:'B',price:.4,diff_type:'update',new_size:8}]};
  const file=join(directory,'l4-orderdata-1-1000.json.gz'),save=()=>writeFile(file,gzipSync(JSON.stringify(data)));await save();
  const result=await backfillL4({directory,market,books});assert.deepEqual(result.books.map(x=>[x.at,x.bidSize]),[[6000,10],[11000,8]]);assert.equal(result.receipts.length,1);assert.match(result.receipts[0].sha256,/^[a-f0-9]{64}$/);
  data.end.bids[0].size=9;await save();const rejected=await backfillL4({directory,market,books});assert.equal(rejected.rejected,1);assert.equal(rejected.books.length,0);
});
