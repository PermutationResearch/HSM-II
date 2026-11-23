// Local, operator-selected recordings only. A replay is a simulation, not a fill record.
import { createHash } from 'node:crypto';
import { readFile, stat } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { gunzipSync } from 'node:zlib';

const MAX_FILE=16*1024*1024, MAX_CONTENT=64*1024*1024, MAX_EVENTS=150000;
const digest=bytes=>createHash('sha256').update(bytes).digest('hex');

export async function replayPinechartRecording({project,recording,scenarios,expected_file_sha256}) {
  if(typeof project!=='string'||typeof recording!=='string'||!Array.isArray(scenarios)||!scenarios.length||scenarios.length>8)throw Error('Provide a Pinechart project, recording, and 1–8 replay scenarios');
  const names=new Set();
  for(const s of scenarios){
    if(!s||typeof s.name!=='string'||!s.name.trim()||s.name.length>80||names.has(s.name))throw Error('Each scenario needs a distinct name');
    names.add(s.name);
    if(!['latencyMs','fillFraction','feeBps'].every(key=>typeof s[key]==='number'&&Number.isFinite(s[key])))throw Error('Each scenario needs explicit latencyMs, fillFraction, and feeBps');
    if(s.quoteMode!==undefined&&!['midpoint','touch','halfway','bounded_halfway','near_best'].includes(s.quoteMode))throw Error('Invalid quote mode');
    if(Object.keys(s).some(key=>!['name','latencyMs','fillFraction','feeBps','quoteMode'].includes(key)))throw Error('Unknown scenario parameter');
  }
  const file=resolve(recording), projectDir=resolve(project);
  if((await stat(file)).size>MAX_FILE)throw Error('Recording exceeds the 16 MiB input limit');
  const fileBytes=await readFile(file);
  if(fileBytes.length>MAX_FILE)throw Error('Recording exceeds the 16 MiB input limit');
  if(expected_file_sha256!==undefined&&(!/^[a-f0-9]{64}$/.test(expected_file_sha256)||digest(fileBytes)!==expected_file_sha256))throw Error('Recording changed since inspection; inspect it again');
  const content=file.endsWith('.gz')?gunzipSync(fileBytes,{maxOutputLength:MAX_CONTENT}):fileBytes;
  if(content.length>MAX_CONTENT)throw Error('Recording exceeds the 64 MiB decompressed limit');
  const lines=content.toString('utf8').split('\n').filter(line=>line.trim());
  if(!lines.length||lines.length>MAX_EVENTS)throw Error('Recording must contain 1–150,000 events');
  const events=lines.map((line,i)=>{try{return JSON.parse(line)}catch{throw Error(`Invalid JSON in recording at line ${i+1}`)}});
  if(events.some(e=>!e||!Number.isFinite(e.time)))throw Error('Every replay event requires a finite timestamp');
  events.sort((a,b)=>a.time-b.time);
  const engineFiles=['src/hip4/replay.ts','src/hip4/paper.ts','src/hip4/queue.ts'];
  const engineHashes=await Promise.all(engineFiles.map(async path=>({path,sha256:digest(await readFile(join(projectDir,path)))})));
  const {register}=await import(pathToFileURL(join(projectDir,'node_modules/tsx/dist/esm/api/index.mjs')).href);
  register();
  const {replayMarket,DEFAULT_REPLAY_CONFIG}=await import(pathToFileURL(join(projectDir,engineFiles[0])).href);
  const results=scenarios.map(({name,...settings})=>{
    const result=replayMarket(events,{...settings,config:{...DEFAULT_REPLAY_CONFIG}});
    // Pinechart falls back to zero if an unsettled mark is unavailable. Do not
    // present that fallback as realized P&L or a completed settlement baseline.
    if(!result.settled){result.netPnl=null;result.grossPnl=null;result.holdPairs=null;}
    return {name,assumptions:{...settings,quoteMode:settings.quoteMode??'midpoint',config:{...DEFAULT_REPLAY_CONFIG}},result};
  });
  const tsxPackage=JSON.parse(await readFile(join(projectDir,'node_modules/tsx/package.json'),'utf8'));
  const engine={files:engineHashes,adapter_sha256:digest(await readFile(new URL(import.meta.url))),node:process.version,tsx_version:tsxPackage.version};engine.sha256=digest(JSON.stringify(engine));
  return {schema:'pinechart-maker-replay/v1',recording:{file_sha256:digest(fileBytes),content_sha256:digest(content),bytes:fileBytes.length,events:events.length},engine,results,note:'Exploratory modeled replay, not observed fills or portfolio returns. Historical source completeness, queue position, execution costs and latency remain assumptions; inspect each result’s book gaps and settlement status. Unsettled P&L and hold-pairs outcomes are unavailable.'};
}
