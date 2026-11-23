import { createHash } from 'node:crypto';
import { execFile } from 'node:child_process';
import { lstat, readFile, readdir, mkdtemp, writeFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { promisify } from 'node:util';
import { gunzipSync } from 'node:zlib';
import { fileURLToPath } from 'node:url';

const execute=promisify(execFile), filename=id=>`classified-${id}.jsonl.gz`;
function recordingPath(directory,id){
  if(!directory||typeof id!=='string'||!/^\d{1,18}$/.test(id))throw Error('Use a recording ID from the configured catalog');
  return join(directory,filename(id));
}
export async function listMakerRecordings(directory){
  if(!directory)return {recordings:[],status:'not_configured'};
  let entries;try{entries=await readdir(directory,{withFileTypes:true})}catch(error){if(error.code==='ENOENT')return {recordings:[],status:'unavailable'};throw error}
  const ids=entries.filter(e=>e.isFile()&&/^classified-\d{1,18}\.jsonl\.gz$/.test(e.name)).map(e=>e.name.slice(11,-9)).sort();
  return {recordings:ids.slice(0,100).map(id=>({id})),truncated:ids.length>100,status:'available',note:'IDs identify local files; inspect each before replay.'};
}
export async function inspectMakerRecording(directory,id){
  const path=recordingPath(directory,id),info=await lstat(path);
  if(!info.isFile()||info.size>16*1024*1024)throw Error('Recording is not a bounded regular file');
  const data=await readFile(path);if(data.length>16*1024*1024)throw Error('Recording exceeds the size limit');
  const content=gunzipSync(data,{maxOutputLength:64*1024*1024}),first=JSON.parse(content.toString('utf8',0,Math.min(content.length,65536)).split('\n',1)[0]);
  if(first.type!=='start'||!first.market||!Number.isFinite(first.market.id)||typeof first.market.coin!=='string')throw Error('Recording does not start with a valid market');
  return {id,file_sha256:createHash('sha256').update(data).digest('hex'),bytes:data.length,market:{id:first.market.id,coin:first.market.coin,title:first.market.title,expiry:first.market.expiry},source:first.source??null,classification:first.archiveTradeClassification??null,note:'Header and file identity inspected; source completeness, historical availability and simulated fills are not verified.'};
}
export async function replayMakerFromCatalog({directory,project,id,expected_file_sha256,scenarios}){
  if(!project)throw Error('Pinechart project is not configured');
  if(typeof expected_file_sha256!=='string'||!/^[a-f0-9]{64}$/.test(expected_file_sha256))throw Error('Inspect the recording and provide its file SHA-256');
  const path=recordingPath(directory,id),info=await lstat(path);if(!info.isFile())throw Error('Recording is not a regular file');
  const cli=fileURLToPath(new URL('./pinechart-maker-replay-cli.mjs',import.meta.url));
  const {stdout}=await execute(process.execPath,[cli,project,path,JSON.stringify(scenarios),expected_file_sha256],{timeout:120000,maxBuffer:2*1024*1024});
  return {...JSON.parse(stdout),recording_id:id};
}

// Capture the reviewed bytes once, then execute against an isolated copy of those bytes.
export async function captureMakerRecording(directory,id,expected){
  if(typeof expected!=='string'||!/^[a-f0-9]{64}$/.test(expected))throw Error('Inspect the recording and provide its file SHA-256');
  const path=recordingPath(directory,id),info=await lstat(path);if(!info.isFile()||info.size>16*1024*1024)throw Error('Recording is not a bounded regular file');
  const bytes=await readFile(path);if(bytes.length>16*1024*1024||createHash('sha256').update(bytes).digest('hex')!==expected)throw Error('Recording changed since inspection; inspect it again');
  return bytes;
}
export async function replayMakerBytes({project,bytes,expected_file_sha256,scenarios}){
  if(!project)throw Error('Pinechart project is not configured');
  const dir=await mkdtemp(join(tmpdir(),'pinechart-maker-'));
  try {
    const path=join(dir,'recording.jsonl.gz');await writeFile(path,bytes,{mode:0o600});
    const cli=fileURLToPath(new URL('./pinechart-maker-replay-cli.mjs',import.meta.url));
    const {stdout}=await execute(process.execPath,[cli,project,path,JSON.stringify(scenarios),expected_file_sha256],{timeout:120000,maxBuffer:2*1024*1024});
    return JSON.parse(stdout);
  } finally {await rm(dir,{recursive:true,force:true});}
}
