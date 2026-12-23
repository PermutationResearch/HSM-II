// Read-only inventory and proposal. There is deliberately no apply/delete command.
import {readdirSync,lstatSync,readFileSync,readlinkSync,existsSync,writeFileSync,statfsSync} from 'node:fs';
import {join,resolve,relative,dirname} from 'node:path';
import {pathToFileURL} from 'node:url';

function scan(path,releaseRoot){
 const files=[],dependencies=new Set();let dataFiles=0;
 function visit(file){const s=lstatSync(file);
  if(s.isSymbolicLink()){const target=resolve(dirname(file),readlinkSync(file)),rel=relative(releaseRoot,target);if(!rel.startsWith('..')&&!rel.startsWith('/'))dependencies.add(rel.split('/')[0]);return}
  if(s.isDirectory()){for(const name of readdirSync(file))visit(join(file,name));return}
  if(!s.isFile())return;
  if(/\.sqlite(?:-(?:wal|shm|journal))?$/.test(file)||file.split('/').some(p=>['research-chats','evidence-blobs'].includes(p)))dataFiles++;
  files.push({key:`${s.dev}:${s.ino}`,bytes:s.size,allocated:s.blocks*512,links:s.nlink});
 }
 visit(path);const unique=new Map(files.map(f=>[f.key,f]));
 return {files,dependencies,dataFiles,logical_bytes:files.reduce((n,f)=>n+f.bytes,0),allocated_bytes:[...unique.values()].reduce((n,f)=>n+f.allocated,0)};
}
function allocation(scans){const files=new Map();for(const scan of scans)for(const f of scan.files){const previous=files.get(f.key);if(previous)previous.selected_links++;else files.set(f.key,{...f,selected_links:1})}
 return {candidate_allocated_bytes:[...files.values()].reduce((n,f)=>n+f.allocated,0),unlink_eligible_allocated_bytes:[...files.values()].filter(f=>f.selected_links===f.links).reduce((n,f)=>n+f.allocated,0),bytes_still_linked_elsewhere:[...files.values()].filter(f=>f.selected_links!==f.links).reduce((n,f)=>n+f.allocated,0)};
}
export function planResearchCleanup({home,protectedReleases,keepPrevious=3,now=()=>Date.now()}){
 home=resolve(home);const root=join(home,'releases');if(!Array.isArray(protectedReleases)||!protectedReleases.length)throw Error('Supply every release referenced by running processes and installed services');
 if(!Number.isInteger(keepPrevious)||keepPrevious<3)throw Error('Keep at least three previous releases');
 const reasons=new Map(),keep=(name,reason)=>{if(!reasons.has(name))reasons.set(name,new Set());reasons.get(name).add(reason)};
 for(const path of protectedReleases){const rel=relative(root,resolve(path));if(!rel||rel.includes('/')||rel.startsWith('..')||!existsSync(join(root,rel)))throw Error('A protected release must be an existing direct child of releases/');keep(rel,'referenced by an installed service or running process')}
 const releases=[];
 for(const name of readdirSync(root)){const path=join(root,name),s=lstatSync(path);if(!s.isDirectory()||s.isSymbolicLink())continue;const measured=scan(path,root);let commit='';try{commit=readFileSync(join(path,'RELEASE_COMMIT'),'utf8').trim()}catch{}
  const suffix=name.match(/^research-(?:(?:monitor-backup|storage)-)?([a-f0-9]{7,40})$/)?.[1],identifiedBuild=!!suffix&&/^[a-f0-9]{40}$/.test(commit)&&commit.startsWith(suffix);
  releases.push({name,path,created_ms:s.birthtimeMs||s.mtimeMs,created_at:new Date(s.birthtimeMs||s.mtimeMs).toISOString(),commit:commit||null,identifiedBuild,family:name.startsWith('research-monitor-backup-')?'monitor':name.startsWith('research-storage-')?'storage':'chat',measured});
  if(!identifiedBuild)keep(name,'build identity needs review');if(measured.dataFiles)keep(name,'contains SQLite or research-data paths');
 }
 const review=[];for(const name of ['integration-candidates','research-backups','backups','telemetry']){const path=join(home,name);if(!existsSync(path))continue;const measured=scan(path,root);for(const dependency of measured.dependencies)keep(dependency,`symlink dependency of retained ${name}`);review.push({path,logical_bytes:measured.logical_bytes,allocated_bytes:measured.allocated_bytes,action:'keep; manual review only',reason:name==='integration-candidates'?'Confirm disposition and preserve source/verification receipts before removing a checkout':name==='telemetry'?'Use the telemetry service retention setting; do not unlink its live database or WAL':'Restore verification and a reviewed daily/weekly policy are required before trimming backups'})}
 for(const family of new Set(releases.map(r=>r.family))){const previous=releases.filter(r=>r.family===family&&r.identifiedBuild&&!reasons.has(r.name)).sort((a,b)=>b.created_ms-a.created_ms||b.name.localeCompare(a.name)).slice(0,keepPrevious);for(const r of previous)keep(r.name,'retained recent rollback release')}
 let grew=true;while(grew){grew=false;for(const r of releases.filter(r=>reasons.has(r.name)))for(const dependency of r.measured.dependencies)if(releases.some(r=>r.name===dependency)){const held=reasons.has(dependency);keep(dependency,`symlink dependency of retained release ${r.name}`);if(!held)grew=true}}
 const proposed=releases.filter(r=>!reasons.has(r.name)),held=releases.filter(r=>reasons.has(r.name));
 const show=r=>({path:r.path,commit:r.commit,created_at:r.created_at,logical_bytes:r.measured.logical_bytes,allocated_bytes:r.measured.allocated_bytes});

 const fs=statfsSync(home);
 return {schema:'research-cleanup-plan/v1',generated_at:new Date(now()).toISOString(),mode:'dry-run-only',deletion_supported:false,home,free_bytes:fs.bavail*fs.bsize,policy:{keep_previous:keepPrevious,protect_service_references:true,protect_symlink_dependencies:true,never_delete:['all SQLite stores and sidecars','research-chats including trash and metadata','evidence-blobs','source recordings and point-in-time observations'],backup_retention_proposal:{daily:7,weekly:4,applied:false},telemetry_retention_days_proposal:30},proposed_release_removals:proposed.map(show),protected_releases:held.map(r=>({...show(r),reasons:[...reasons.get(r.name)]})),estimate: {...allocation(proposed.map(r=>r.measured)),note:'Counts file allocation once and excludes inodes with surviving hard links. APFS clones, snapshots and directory metadata can make actual reclaimed space differ; this is not a guarantee.'},manual_review:review};
}
async function main(){let home=null,output=null;const protectedReleases=[];for(let i=2;i<process.argv.length;i++){const flag=process.argv[i];if(!['--home','--protect','--out'].includes(flag)||!process.argv[i+1])throw Error('usage: research-cleanup-plan.mjs --home PATH --protect RELEASE [--protect RELEASE ...] [--out REPORT.json]; dry-run only');const value=process.argv[++i];if(flag==='--home')home=value;else if(flag==='--out')output=value;else protectedReleases.push(value)}if(!home)throw Error('--home is required');const plan=planResearchCleanup({home,protectedReleases});if(output){writeFileSync(output,JSON.stringify(plan,null,2)+'\n',{flag:'wx',mode:0o600});console.log(JSON.stringify({report:resolve(output),proposed_release_removals:plan.proposed_release_removals.length,protected_releases:plan.protected_releases.length,...plan.estimate}))}else console.log(JSON.stringify(plan,null,2))}
if(import.meta.url===pathToFileURL(process.argv[1]??'').href)await main();
