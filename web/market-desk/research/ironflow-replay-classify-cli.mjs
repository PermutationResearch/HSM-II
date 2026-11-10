#!/usr/bin/env node
import {readFile,writeFile,stat} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {pathToFileURL} from 'node:url';
import {basename} from 'node:path';
import {zstdDecompressSync,gzipSync} from 'node:zlib';
import {classifyArchiveRecording} from './ironflow-replay-classify.mjs';

const [recording,output,revision,readerPath,inventoryPath,...paths]=process.argv.slice(2);
const digest=bytes=>createHash('sha256').update(bytes).digest('hex');
try {
  if (!recording || !output || !readerPath || !inventoryPath || !paths.length || !/\.jsonl(?:\.gz)?$/.test(output)) throw Error('Usage: node ironflow-replay-classify-cli.mjs <recording.jsonl> <new-output.jsonl[.gz]> <revision> <hyparquet-node-module> <inventory.json> <YYYY-MM-DD.parquet>...');
  const inventoryBytes=await readFile(inventoryPath),inventory=JSON.parse(inventoryBytes);
  if(inventory.id!=='ironflow/hyperliquid-outcomes'||inventory.sha!==revision||!Array.isArray(inventory.siblings))throw Error('Inventory dataset or revision does not match');
  const bytes=await readFile(recording);
  const events=bytes.toString('utf8').trim().split('\n').map(JSON.parse);
  const reader=await import(pathToFileURL(readerPath).href),shards=[];
  for(const path of paths){
    const name=basename(path),match=/^(\d{4}-\d{2}-\d{2})\.parquet$/.exec(name),info=await stat(path);
    if(!match || !info.isFile() || info.size>32*1024*1024) throw Error('Each shard must be a dated Parquet file no larger than 32 MiB');
    const day=Date.parse(`${match[1]}T00:00:00Z`);
    if(!Number.isFinite(day)||new Date(day).toISOString().slice(0,10)!==match[1])throw Error('Invalid shard date');
    const contents=await readFile(path),hash=digest(contents),entries=inventory.siblings.filter(x=>x.rfilename===`data/fills/${name}`);
    if(entries.length!==1||entries[0]?.lfs?.sha256!==hash)throw Error(`Inventory hash mismatch for ${name}`);
    const file=await reader.asyncBufferFromFile(path);
    const fills=await reader.parquetReadObjects({file,columns:['coin','timestamp','dir','crossed','tid','price','size','side'],compressors:{ZSTD:zstdDecompressSync}});
    shards.push({day,sha256:hash,fills});
  }
  const result=classifyArchiveRecording({events,shards,revision});
  const classifiedStart=result.events.find(e=>e.type==='start' && e.source==='0xArchive');
  classifiedStart.archiveTradeClassificationEvidence={...result.provenance,recording_sha256:digest(bytes),inventory_sha256:digest(inventoryBytes)};
  const data=result.events.map(e=>JSON.stringify(e)).join('\n')+'\n';
  const fileBytes=output.endsWith('.gz')?gzipSync(data):Buffer.from(data);
  await writeFile(output,fileBytes,{flag:'wx'});
  console.log(JSON.stringify({...result.provenance,recording_sha256:digest(bytes),inventory_sha256:digest(inventoryBytes),output_sha256:digest(data),file_sha256:digest(fileBytes),output,warning:'Inventory consistency does not prove source authenticity, complete trade or book coverage, actual queue position, or realized fills.'}));
} catch(error) {console.error(`Ironflow replay classification failed: ${error.message}`);process.exitCode=1;}
