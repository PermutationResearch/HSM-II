// Private, non-overwriting, per-store online snapshots; not an atomic cross-store restore point.
import { DatabaseSync, backup } from 'node:sqlite';
import { createHash } from 'node:crypto';
import { chmodSync, existsSync, mkdirSync, readFileSync, statSync, statfsSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { homedir } from 'node:os';
import { pathToFileURL } from 'node:url';
const FLOOR=3*1024**3;
export async function backupResearchStores({output,sources,freeBytes=path=>{const s=statfsSync(path);return s.bavail*s.bsize;},minFree=FLOOR}) {
  if(!output||!sources||!Object.keys(sources).length)throw new Error('Specify an output directory and sources');
  output=resolve(output);if(existsSync(output))throw new Error('Backup output already exists');
  for(const [name,path] of Object.entries(sources))if(!/^[a-z_]+$/.test(name)||!existsSync(path))throw new Error(`Backup source unavailable: ${name}`);
  const total=Object.values(sources).reduce((sum,path)=>sum+statSync(path).size+(existsSync(path+'-wal')?statSync(path+'-wal').size:0),0);
  let parent=dirname(output);while(!existsSync(parent)&&dirname(parent)!==parent)parent=dirname(parent);
  if(freeBytes(parent)<minFree+2*total)throw new Error('Insufficient free space for backup and reserve');
  mkdirSync(dirname(output),{recursive:true,mode:0o700});mkdirSync(output,{mode:0o700});const stores=[];
  for(const [name,path] of Object.entries(sources)) {
    const started_at=new Date().toISOString();
    if(name==='ledger') {
      const data=readFileSync(path);const parsed=JSON.parse(data);if(!Array.isArray(parsed.decisions))throw new Error('Decision ledger is invalid');
      const target=join(output,'ledger.json');writeFileSync(target,data,{mode:0o600,flag:'wx'});stores.push({name,file:'ledger.json',sha256:createHash('sha256').update(data).digest('hex'),started_at,completed_at:new Date().toISOString()});
    } else {
      const file=`${name}.sqlite`,target=join(output,file),sourceDb=new DatabaseSync(path,{readOnly:true});
      try {await backup(sourceDb,target);}finally{sourceDb.close();}
      chmodSync(target,0o600);const copy=new DatabaseSync(target,{readOnly:true});let check;
      try {check=copy.prepare('PRAGMA quick_check').all().map(row=>Object.values(row)[0]);}finally{copy.close();}
      if(check.length!==1||check[0]!=='ok')throw new Error(`Snapshot failed quick_check: ${name}`);
      stores.push({name,file,quick_check:'ok',sha256:createHash('sha256').update(readFileSync(target)).digest('hex'),started_at,completed_at:new Date().toISOString()});
    }
  }
  const report={schema:'research-backup/v1',complete:true,stores,limitations:'Individual snapshots at different times; recordings and external sources are not included. quick_check is not an application restore drill.'};
  writeFileSync(join(output,'manifest.json'),JSON.stringify(report,null,2)+'\n',{mode:0o600,flag:'wx'});return report;
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  if(process.argv.length!==3||['--help','-h'].includes(process.argv[2])){console.log('Usage: node research/backup.mjs OUTPUT_DIRECTORY\nCreates private per-store snapshots; does not copy Pinechart recordings.');process.exitCode=process.argv.length===3?0:2;}
  else {const h=homedir();try{const result=await backupResearchStores({output:process.argv[2],sources:{journal:join(h,'.market-desk','harness.sqlite'),archive:join(h,'.market-desk','research-observations.sqlite'),catalog:join(h,'.market-desk','research.sqlite'),pinechart:join(h,'.pinechart','hip4-paper.sqlite'),ledger:join(h,'alloiq-replica','data','state','decision_ledger.json')}});console.log(JSON.stringify(result,null,2));}catch(error){console.error(`Backup failed: ${error.message}`);process.exitCode=1;}}
}
