import test from 'node:test';
import assert from 'node:assert/strict';
import {PassThrough} from 'node:stream';
import {EventEmitter} from 'node:events';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createYfinanceReader} from '../research/yfinance-reader.mjs';

test('one warm worker, concurrent coalescing and immutable cached receipt; failed and partial batches are not cached',async()=>{
  const home=mkdtempSync(join(tmpdir(),'yfinance-reader-'));let spawns=0,calls=0,time=1000,mode='ok';
  const reader=createYfinanceReader({home,env:{RESEARCH_YFINANCE_PYTHON:process.execPath},now:()=>time,spawnImpl:()=>{
    spawns++;const process=new EventEmitter();process.stdin=new PassThrough();process.stdout=new PassThrough();process.stderr=new PassThrough();process.kill=()=>{process.emit('exit',0)};
    process.stdin.on('data',data=>{calls++;const request=JSON.parse(data);setImmediate(()=>process.stdout.write(JSON.stringify({id:request.id,...(mode==='error'?{error:'TestFailure'}:{result:{rows:[{symbol:'SPY',observed_at:100}],partial:mode==='partial'}})})+'\n'))});return process;
  }});
  try{
    const a={symbols:['SPY'],start:'2026-01-01',end:'2026-11-17',interval:'1d'};
    const [one,two]=await Promise.all([reader.read(a),reader.read(a)]);assert.equal(spawns,1);assert.equal(calls,1);one.rows[0].symbol='bad';assert.equal(two.rows[0].symbol,'SPY');
    time+=1000;const cached=await reader.read(a);assert.equal(cached.cache.hit,true);assert.equal(cached.rows[0].observed_at,100);
    time+=31000;await reader.read(a);assert.equal(calls,2);assert.equal(spawns,1);
    mode='partial';const b={...a,start:'2025-01-01'};await reader.read(b);await reader.read(b);assert.equal(calls,4);
    mode='error';const c={...a,start:'2024-01-01'};await assert.rejects(reader.read(c),/TestFailure/);await assert.rejects(reader.read(c),/TestFailure/);assert.equal(calls,6);
  }finally{reader.close();rmSync(home,{recursive:true,force:true})}
});
