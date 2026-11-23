import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {spawnSync} from 'node:child_process';

test('Parquet intake requests contract identity and selects only the requested coin',()=>{
 const dir=mkdtempSync(join(tmpdir(),'ironflow-cli-'));
 try{
  const file=join(dir,'fixture.parquet'),reader=join(dir,'reader.mjs');writeFileSync(file,'fixture');
  writeFileSync(reader,`export async function asyncBufferFromFile(){return new ArrayBuffer(0)};export async function parquetReadObjects({columns}){if(!columns.includes('coin'))throw Error('coin column missing');return [{market_id:1,coin:'#10',crossed:true,dir:'Buy',timestamp:new Date('2026-01-01T00:00:01Z'),price:.4,notional_usd:1},{market_id:1,coin:'#11',crossed:true,dir:'Buy',timestamp:new Date('2026-01-01T00:00:02Z'),price:.9,notional_usd:1}]}`);
  const cli=new URL('../research/ironflow-outcomes-cli.mjs',import.meta.url).pathname,run=spawnSync(process.execPath,[cli,file,'1','#10','a'.repeat(40),reader],{encoding:'utf8'});assert.equal(run.status,0,run.stderr);const result=JSON.parse(run.stdout);assert.equal(result.provenance.coin,'#10');assert.equal(result.rows[0].facts.last_trade_price.value,.4);assert.equal(result.rows[0].facts.taker_trade_count.value,1);
  const missing=spawnSync(process.execPath,[cli,file,'1','a'.repeat(40),reader],{encoding:'utf8'});assert.notEqual(missing.status,0);assert.match(missing.stderr,/contract-coin/);
 }finally{rmSync(dir,{recursive:true,force:true})}
});
