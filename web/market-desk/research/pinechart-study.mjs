// Refresh a private study from explicitly receipt-marked local recordings only.
import { existsSync, readdirSync, statSync, statfsSync, mkdtempSync, mkdirSync, readFileSync, writeFileSync, renameSync, rmSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { tmpdir } from 'node:os';
import { spawnSync } from 'node:child_process';
const GENERATOR='workspace-research-pinechart/v1', MAX_BYTES=64*1024**2;
export function refreshPinechartStudy({project,paperDir,output,run=spawnSync,maxBytes=MAX_BYTES,freeBytes=path=>{const s=statfsSync(path);return s.bavail*s.bsize;},minFree=3*1024**3,now=Date.now}) {
  const recordings=join(paperDir,'hip4-recordings');
  if(!existsSync(recordings)||!existsSync(join(project,'scripts','hip4-regime-study.ts')))return {status:'source_unavailable'};
  let parent=dirname(output);while(!existsSync(parent)&&dirname(parent)!==parent)parent=dirname(parent);
  if(freeBytes(parent)<minFree)return {status:'paused_low_disk',minimum_free_bytes:minFree};
  if(existsSync(output)){const old=JSON.parse(readFileSync(output,'utf8'));if(old.generated_by!==GENERATOR)throw new Error('Study path contains a file not owned by this collector');}
  const files=[];let bytes=0,unmarked=0;
  for(const file of readdirSync(recordings).filter(name=>/^\d+\.jsonl$/.test(name)).sort()) {
    const path=join(recordings,file),size=statSync(path).size;
    if(size>maxBytes)return {status:'paused_size_limit',recordings:files.length,bytes:size,max_bytes:maxBytes};
    const raw=readFileSync(path);if(raw.length>maxBytes)return {status:'paused_size_limit',recordings:files.length,bytes:raw.length,max_bytes:maxBytes};
    // Ignore an incomplete trailing write; only complete JSONL records are replayed.
    const text=raw.toString('utf8'),lastNewline=text.lastIndexOf('\n');if(lastNewline<0){unmarked++;continue}
    const lines=text.slice(0,lastNewline).split('\n');let marker=-1,startEvent=null;
    for(let i=0;i<lines.length;i++){try{const event=JSON.parse(lines[i]);if(event.type==='start'&&event.source==='pinechart-local-receipt/v1'){marker=i;startEvent=event;break}}catch{}}
    if(marker<0){unmarked++;continue}
    const content=lines.slice(marker).join('\n')+'\n',selectedBytes=Buffer.byteLength(content);bytes+=selectedBytes;
    if(bytes>maxBytes)return {status:'paused_size_limit',recordings:files.length+1,bytes,max_bytes:maxBytes};
    files.push({file,content,startEvent});
  }
  if(!files.length)return {status:'no_receipt_marked_recordings',recordings:0,unmarked_recordings:unmarked,note:'No receipt-marked recordings available; previous study retained if present.'};
  if(freeBytes(parent)<minFree+bytes)return {status:'paused_low_disk',minimum_free_bytes:minFree,required_temporary_bytes:bytes};
  const dir=mkdtempSync(join(tmpdir(),'pinechart-research-'));
  try {
    let study={schema:'hip4-regime-study/v1',rows:[],errors:[]};
    if(files.length){const target=join(dir,'hip4-recordings');mkdirSync(target);for(const file of files)writeFileSync(join(target,file.file),file.content,{mode:0o600});
      const result=run(process.execPath,['--import','tsx',join(project,'scripts','hip4-regime-study.ts')],{cwd:project,env:{...process.env,PINECHART_PAPER_DIR:dir},encoding:'utf8',timeout:120000,maxBuffer:20_000_000});
      if(result.error||result.status!==0)throw new Error(`Pinechart study failed: ${(result.error?.message||result.stderr||'nonzero exit').slice(0,300)}`);
      study=JSON.parse(result.stdout);if(study.schema!=='hip4-regime-study/v1'||!Array.isArray(study.rows))throw new Error('Pinechart returned an invalid study');
      if(!Array.isArray(study.errors))return {status:'incomplete',recordings:files.length,bytes,study_errors:null};
      const time=now(),pending=study.errors.filter(error=>{const file=files.find(item=>item.file===error?.file),start=file?.startEvent;return ['insufficient initial book observations','no events after feature window'].includes(error?.reason)&&Number.isFinite(start?.time)&&start.time<=time&&time-start.time<=360000&&String(start.market?.id)===file.file.slice(0,-6)&&Number.isFinite(start.market?.expiry)&&start.market.expiry>time});
      if(study.errors.length&&(pending.length!==study.errors.length||!study.rows.length))return {status:'incomplete',recordings:files.length,bytes,study_errors:study.errors.length,pending_recordings:pending.length,errors:study.errors.slice(0,10)};
      study.collector_pending_recordings=pending.length;

    }
    study.generated_by=GENERATOR;study.generated_at=Math.floor(Date.now()/1000);study.source_recordings=files.length;
    mkdirSync(dirname(output),{recursive:true,mode:0o700});const temporary=join(dirname(output),`.pinechart-study-${process.pid}.tmp`);
    try{writeFileSync(temporary,JSON.stringify(study),{mode:0o600,flag:'wx'});renameSync(temporary,output);}finally{if(existsSync(temporary))rmSync(temporary);}
    return {status:study.collector_pending_recordings?'partial_pending':'ok',recordings:files.length,bytes,study_rows:study.rows.length,study_errors:study.errors?.length||0,pending_recordings:study.collector_pending_recordings||0};
  } finally {rmSync(dir,{recursive:true,force:true});}
}
