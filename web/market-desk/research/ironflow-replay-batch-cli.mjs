#!/usr/bin/env node
import {readFile,writeFile,readdir,open,mkdtemp,rm,unlink,statfs} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {createHash} from 'node:crypto';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {fileURLToPath} from 'node:url';
import {archiveShardPlan} from './ironflow-replay-batch.mjs';

const [archiveDir,outputDir,revision,readerPath,inventoryPath,...extra]=process.argv.slice(2);
const run=promisify(execFile),hash=b=>createHash('sha256').update(b).digest('hex');
const classify=fileURLToPath(new URL('./ironflow-replay-classify-cli.mjs',import.meta.url));
let cacheDir;
try {
  if(!archiveDir||!outputDir||!/^[0-9a-f]{40}$/.test(revision??'')||!readerPath||!inventoryPath||extra.length)throw Error('Usage: node ironflow-replay-batch-cli.mjs <archive-directory> <existing-output-directory> <revision> <hyparquet-node-module> <inventory.json>');
  const inventory=JSON.parse(await readFile(inventoryPath,'utf8'));
  if(inventory.id!=='ironflow/hyperliquid-outcomes'||inventory.sha!==revision||!Array.isArray(inventory.siblings))throw Error('Inventory dataset or revision does not match');
  const names=(await readdir(archiveDir)).filter(n=>/^archive-\d+\.jsonl$/.test(n));
  if(!names.length)throw Error('No archive recordings found');
  const plans=[];let failures=0;
  for(const name of names){
    const handle=await open(join(archiveDir,name),'r');let text;
    try{const b=Buffer.alloc(16384),{bytesRead}=await handle.read(b,0,b.length,0);text=b.subarray(0,bytesRead).toString().split('\n')[0];}finally{await handle.close();}
    try{plans.push({name,...archiveShardPlan(name,JSON.parse(text),inventory)});}catch(error){failures++;console.log(JSON.stringify({name,status:'failed',error:error.message}));}
  }
  plans.sort((a,b)=>a.shards[0].day.localeCompare(b.shards[0].day)||a.id.localeCompare(b.id));
  cacheDir=await mkdtemp(join(tmpdir(),'ironflow-batch-shards-'));const cached=new Map();
  for(const plan of plans){
    try{
      const disk=await statfs(outputDir);if(disk.bavail*disk.bsize<512*1024*1024)throw Error('Temporary-work free-space reserve reached');
      const needed=new Set(plan.shards.map(x=>x.day));
      for(const [day,path] of cached)if(!needed.has(day)){await unlink(path);cached.delete(day);}
      for(const shard of plan.shards)if(!cached.has(shard.day)){
        const url=`https://huggingface.co/datasets/ironflow/hyperliquid-outcomes/resolve/${revision}/data/fills/${shard.day}.parquet`;
        const response=await fetch(url,{signal:AbortSignal.timeout(120000)});if(!response.ok)throw Error(`Shard ${shard.day} returned HTTP ${response.status}`);
        const bytes=Buffer.from(await response.arrayBuffer());if(bytes.length!==shard.size||hash(bytes)!==shard.sha256)throw Error(`Shard ${shard.day} does not match the inventory`);
        const path=join(cacheDir,`${shard.day}.parquet`);await writeFile(path,bytes,{flag:'wx'});cached.set(shard.day,path);
      }
      const output=join(resolve(outputDir),`classified-${plan.id}.jsonl.gz`);
      const {stdout}=await run(process.execPath,[classify,join(resolve(archiveDir),plan.name),output,revision,resolve(readerPath),resolve(inventoryPath),...plan.shards.map(s=>cached.get(s.day))],{maxBuffer:1024*1024});
      console.log(JSON.stringify({name:plan.name,status:'classified',receipt:JSON.parse(stdout)}));
    }catch(error){failures++;console.log(JSON.stringify({name:plan.name,status:'failed',error:(error.stderr||error.message).trim().slice(0,1000)}));if(error.message==='Temporary-work free-space reserve reached')throw error;}
  }
  if(failures)process.exitCode=1;
} catch(error){console.error(`Ironflow batch failed: ${error.message}`);process.exitCode=1;}
finally {if(cacheDir)await rm(cacheDir,{recursive:true,force:true});}
