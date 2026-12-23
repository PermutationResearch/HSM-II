// Cold build/candidate trees are copied and hash-verified on the external vault before replacing the local tree
// with a pointer. Live research stores are never eligible; unknown source contents are archived, never discarded.
import {execFileSync} from 'node:child_process';
import {readdirSync,readFileSync,lstatSync,readlinkSync,mkdirSync,createReadStream,existsSync,rmSync,symlinkSync,mkdtempSync,statfsSync,chmodSync} from 'node:fs';
import {join,resolve,relative,basename,dirname} from 'node:path';
import {homedir,tmpdir} from 'node:os';
import {createHash} from 'node:crypto';
import {durableWrite,syncPath} from '../../research/core/durable-file.mjs';
import {planResearchCleanup} from './research-cleanup-plan.mjs';
const digest=value=>createHash('sha256').update(JSON.stringify(value)).digest('hex');
// Follow only release/candidate aliases, never external package trees. A dependency is protected even when
// its marker is stale; processes often open the final package path and hide the intermediate release alias.
export function expandArtifactReferences(home,initial){
 const roots=[join(home,'releases'),join(home,'integration-candidates')],found=new Set(initial);
 const collect=target=>{for(const root of roots){const rel=relative(root,target);if(rel&&!rel.startsWith('..')&&!rel.startsWith('/'))found.add(join(root,rel.split('/')[0]))}};
 const visit=path=>{const s=lstatSync(path);if(s.isSymbolicLink()){collect(resolve(dirname(path),readlinkSync(path)));return}if(s.isDirectory())for(const name of readdirSync(path))visit(join(path,name));};
 for(const path of found)if(existsSync(path))visit(path);
 return found;
}
export function artifactReferences(home){
 const roots=[join(home,'releases'),join(home,'integration-candidates')],found=new Set();
 const collect=text=>{for(const root of roots){const escaped=root.replace(/[.*+?^${}()|[\]\\]/g,'\\$&'),pattern=new RegExp(escaped+'/([^/\\s"\'<>]+)','g');for(const m of text.matchAll(pattern))found.add(join(root,m[1]))}};
 const agents=join(homedir(),'Library/LaunchAgents');
 if(existsSync(agents))for(const name of readdirSync(agents).filter(n=>n.endsWith('.plist'))){
  const path=join(agents,name),raw=readFileSync(path,'utf8');let data;
  try{data=JSON.parse(execFileSync('/usr/bin/plutil',['-convert','json','-o','-',path],{timeout:5000}))}catch{if(raw.includes(home))throw Error('Cannot inspect a desk launch configuration');continue}
  collect(JSON.stringify(data));for(const arg of data.ProgramArguments||[])if(String(arg).startsWith(home+'/start-')&&existsSync(arg))collect(readFileSync(arg,'utf8'));
 }
 collect(execFileSync('/bin/ps',['-axo','command='],{encoding:'utf8',timeout:10000,maxBuffer:32*1024**2}));
 collect(execFileSync('/usr/sbin/lsof',['-nP','-u',String(process.getuid()),'-F','n'],{encoding:'utf8',timeout:20000,maxBuffer:32*1024**2}));
 return expandArtifactReferences(home,found);
}
async function fileHash(path){const hash=createHash('sha256');for await(const chunk of createReadStream(path))hash.update(chunk);return hash.digest('hex')}
async function inventory(root){
 const entries=[];function visit(path){const stat=lstatSync(path),name=relative(root,path);
  if(stat.isSymbolicLink()){entries.push({path:name,type:'link',target:readlinkSync(path),mode:stat.mode&0o777});return}
  if(stat.isDirectory()){entries.push({path:name,type:'dir',mode:stat.mode&0o777});for(const child of readdirSync(path).sort())visit(join(path,child));return}
  if(!stat.isFile())throw Error('Special file in artifact tree; preserved for review');
  entries.push({path:name,type:'file',mode:stat.mode&0o777,bytes:stat.size});
 }visit(root);const files=entries.filter(e=>e.type==='file');
 for(let i=0;i<files.length;i+=16)await Promise.all(files.slice(i,i+16).map(async e=>{e.sha256=await fileHash(join(root,e.path))}));
 return entries;
}
export async function archiveArtifact({home,source,archiveRoot,references=()=>artifactReferences(home),pack=(from,to)=>execFileSync('/usr/bin/tar',['-cf',to,'-C',from,'.'],{env:{...process.env,COPYFILE_DISABLE:'1'},timeout:30*60000,maxBuffer:1024**2})}){
 const root=resolve(home),path=resolve(source),allowed=[join(root,'releases'),join(root,'integration-candidates')];
 if(!allowed.includes(dirname(path))||lstatSync(path).isSymbolicLink()||references().has(path))return {status:'protected',source:path};
 const before=await inventory(path);
 if(before.some(e=>/\.sqlite(?:-(?:wal|shm|journal))?$/.test(e.path)||e.path.split('/').some(n=>['research-chats','evidence-blobs'].includes(n))))return {status:'contains_research_data',source:path};
 const identity=digest(before),name=basename(path)+'-'+identity.slice(0,12)+'-pack',target=join(archiveRoot,name),partial=join(archiveRoot,'.partial-'+name);
 mkdirSync(archiveRoot,{recursive:true,mode:0o700});
 if(!existsSync(target)){
  mkdirSync(partial,{recursive:true,mode:0o700});
  // One portable pack is replayed locally before publication or local removal.
  // Replaying the pack on the Mac avoids thousands of flush barriers in the USB disk image.
  const needed=before.reduce((n,e)=>n+(e.bytes||0),0),free=statfsSync(tmpdir());
  if(free.bavail*free.bsize<needed+3*1024**3)throw Error('Not enough temporary space to verify the archive; source preserved');
  const packed=join(partial,'source.tar'),temporary=mkdtempSync(join(tmpdir(),'research-build-restore-')),restored=join(temporary,'tree');
  try{
   pack(path,packed);
   mkdirSync(restored,{mode:0o700});execFileSync('/usr/bin/tar',['-xpf',packed,'-C',restored],{env:{...process.env,COPYFILE_DISABLE:'1'},timeout:30*60000,maxBuffer:1024**2});
   chmodSync(restored,before.find(e=>e.path==='').mode);
   if(digest(await inventory(restored))!==identity||digest(await inventory(path))!==identity)throw Error('Archive replay differs; local source preserved');
   syncPath(packed);
  }finally{rmSync(temporary,{recursive:true,force:true})}
  durableWrite(join(partial,'manifest.json'),JSON.stringify({schema:'research-artifact-archive/v3',source:path,identity,durable_archive:'source.tar',archive_sha256:await fileHash(packed),entries:before,verified_at:new Date().toISOString()},null,1)+'\n');
  durableWrite(join(partial,'RESTORE.txt'),'This cold build is preserved in source.tar. Verify its SHA-256 against manifest.json, then restore into an empty folder with: tar -xpf source.tar -C /absolute/empty-folder\nThe manifest records every original path, file hash, mode and symlink.\n');
  const {renameSync}=await import('node:fs');renameSync(partial,target);syncPath(archiveRoot);
 }else{const proof=JSON.parse(readFileSync(join(target,'manifest.json'),'utf8'));if(proof.identity!==identity||proof.archive_sha256!==await fileHash(join(target,'source.tar')))throw Error('Existing archive does not match; source preserved')} 
 if(references().has(path))return {status:'became_active',source:path,archive:target};
 const indexPath=join(home,'research-artifact-archives.json');let index={archives:[]};try{index=JSON.parse(readFileSync(indexPath,'utf8'))}catch{}
 index.archives.push({source:path,archive:target,identity,verified_at:new Date().toISOString()});durableWrite(indexPath,JSON.stringify(index,null,1)+'\n');
 rmSync(path,{recursive:true,force:false});symlinkSync(target,path,'dir');syncPath(dirname(path));
 return {status:'archived',source:path,archive:target,files:before.filter(e=>e.type==='file').length};
}
export async function retainArtifacts({home,archiveRoot,force=false,now=()=>Date.now(),references=()=>artifactReferences(home)}){
 const statePath=join(home,'research-storage-maintenance.json'),day=new Date(now()).toISOString().slice(0,10);let previous;try{previous=JSON.parse(readFileSync(statePath,'utf8'))}catch{}
 if(!force&&previous?.day===day)return {status:'recent',archives:[]};
 const active=references(),protectedReleases=[...active].filter(p=>dirname(p)===join(home,'releases'));
 if(!protectedReleases.length)throw Error('No active release references found; refusing artifact cleanup');
 const plan=planResearchCleanup({home,protectedReleases}),selected=new Set(plan.proposed_release_removals.map(r=>r.path));
 const rollback=plan.protected_releases.filter(r=>r.reasons.includes('retained recent rollback release')),cutoff=rollback.length>=3?Math.min(...rollback.map(r=>Date.parse(r.created_at))):-Infinity;
 for(const r of plan.protected_releases)if(r.reasons.length===1&&r.reasons[0]==='build identity needs review'&&Date.parse(r.created_at)<cutoff)selected.add(r.path);
 const candidates=join(home,'integration-candidates');if(existsSync(candidates))for(const name of readdirSync(candidates)){const path=join(candidates,name);if(lstatSync(path).isDirectory()&&!active.has(path)&&existsSync(join(path,'candidate.json'))&&existsSync(join(path,'verification.json')))selected.add(path)}
 const archives=[];for(const source of selected)archives.push(await archiveArtifact({home,source,archiveRoot,references}));
 const result={status:'ok',day,archives,protected_releases:plan.protected_releases.filter(r=>!selected.has(r.path)).map(r=>r.path)};durableWrite(statePath,JSON.stringify(result,null,1)+'\n');return result;
}
