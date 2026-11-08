import {fileURLToPath} from 'node:url';
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {gunzipSync} from 'node:zlib';
const dir=mkdtempSync(join(tmpdir(),'ironflow-cli-test-'));
try {
  const hash=x=>createHash('sha256').update(x).digest('hex'),rev='a'.repeat(40),market={id:1,coin:'#10',expiry:2000};
  const recording=join(dir,'input.jsonl'),out=join(dir,'classified-1.jsonl.gz'),shard=join(dir,'1970-01-01.parquet'),reader=join(dir,'reader.mjs'),inventory=join(dir,'inventory.json');
  writeFileSync(recording,JSON.stringify({type:'start',time:1000,requestedStart:1000,market,source:'0xArchive'})+'\n'+JSON.stringify({type:'trade',time:1200,market,trade:{time:1200,id:'1',side:'B',price:.5,size:2}})+'\n');
  writeFileSync(shard,JSON.stringify([{coin:'#10',timestamp:1200,tid:1,crossed:true,dir:'Buy',side:'buy',price:.5,size:2}]));
  writeFileSync(reader,"import {readFile} from 'node:fs/promises'; export async function asyncBufferFromFile(p){return p} export async function parquetReadObjects({file}){return JSON.parse(await readFile(file,'utf8')).map(x=>({...x,timestamp:new Date(x.timestamp)}))}");
  writeFileSync(inventory,JSON.stringify({id:'ironflow/hyperliquid-outcomes',sha:rev,siblings:[{rfilename:'data/fills/1970-01-01.parquet',lfs:{sha256:hash(readFileSync(shard))}}]}));
  const cli=fileURLToPath(new URL('../research/ironflow-replay-classify-cli.mjs',import.meta.url)),run=(output)=>spawnSync(process.execPath,[cli,recording,output,rev,reader,inventory,shard],{encoding:'utf8'});
  const ok=run(out);assert.equal(ok.status,0,ok.stderr);const receipt=JSON.parse(ok.stdout),compressed=readFileSync(out),data=gunzipSync(compressed),saved=JSON.parse(data.toString().split('\n')[0]);
  assert.equal(receipt.output_sha256,hash(data));assert.equal(receipt.file_sha256,hash(compressed));assert.equal(saved.archiveTradeClassificationEvidence.inventory_sha256,hash(readFileSync(inventory)));
  writeFileSync(shard,'tampered');const bad=join(dir,'bad.jsonl.gz'),failure=run(bad);assert.notEqual(failure.status,0);assert.match(failure.stderr,/hash/i);assert.equal(existsSync(bad),false);
  console.log('Ironflow classification CLI: inventory verification, gzip output and mismatch refusal passed');
} finally {rmSync(dir,{recursive:true,force:true});}
