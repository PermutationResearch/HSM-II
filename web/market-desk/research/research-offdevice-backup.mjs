import {execFileSync} from 'node:child_process';
import {existsSync,mkdirSync,readFileSync,copyFileSync,renameSync,readdirSync,rmSync,statSync} from 'node:fs';
import {join,resolve,dirname,basename} from 'node:path';
import {createHash} from 'node:crypto';
import {durableWrite,syncPath} from '../../research/core/durable-file.mjs';
import {backupRetention} from './research-backup-retention.mjs';
const hash=path=>createHash('sha256').update(readFileSync(path)).digest('hex');
const plist=(program,args)=>JSON.parse(execFileSync('/usr/bin/plutil',['-convert','json','-o','-','--','-'],{input:execFileSync(program,args,{timeout:10000}),timeout:10000}));
export function inspectBackupDestination(config){
 const volume=plist('/usr/sbin/diskutil',['info','-plist',config.mountPath]);
 const backing=plist('/usr/sbin/diskutil',['info','-plist',config.backingRoot]);
 const images=plist('/usr/bin/hdiutil',['info','-plist']).images||[];
 const image=images.find(i=>(i['system-entities']||[]).some(e=>e['mount-point']===config.mountPath));
 if(volume.VolumeUUID!==config.volumeUUID||backing.VolumeUUID!==config.backingUUID||backing.Internal!==false||backing.BusProtocol!=='USB'||!image?.['image-path']?.startsWith(config.backingRoot+'/'))throw Error('Configured external backup volume is not mounted');
 return {mountPath:config.mountPath,volumeUUID:volume.VolumeUUID};
}
export async function syncOffdeviceBackup({home,source,config,verify,isVerified,inspect=inspectBackupDestination,now=()=>Date.now(),deviceId=path=>statSync(path).dev}){
 let mounted;try{mounted=inspect(config)}catch{return {status:'unavailable'}}
 if(!isVerified(source))return {status:'source_not_verified'};
 const root=resolve(mounted.mountPath,config.folder||'Research Chat Backups');
 if(!root.startsWith(resolve(mounted.mountPath)+'/'))throw Error('Backup folder must be inside the configured volume');
 mkdirSync(root,{recursive:true,mode:0o700});
 if(deviceId(root)===deviceId(home)||deviceId(root)!==deviceId(mounted.mountPath))throw Error('Backup destination is not on the configured separate volume');
 const name=basename(source);if(!/^research-\d{8}T\d{6}Z$/.test(name))throw Error('Unknown backup folder name');
 const fingerprint=hash(join(source,'manifest.json')),target=join(root,name),partial=join(root,'.partial-'+name),manifest=JSON.parse(readFileSync(join(source,'manifest.json'),'utf8'));
 if(existsSync(target)){
  if(!existsSync(join(target,'manifest.json'))||hash(join(target,'manifest.json'))!==fingerprint)return {status:'snapshot_conflict',dir:target};
  let proof;try{proof=JSON.parse(readFileSync(join(target,'offdevice-verified.json'),'utf8'))}catch{}
  const complete=manifest.files.every(f=>existsSync(join(target,f.path))&&statSync(join(target,f.path)).size===f.bytes);
  if(complete&&isVerified(target)&&proof?.source_manifest_sha256===fingerprint&&now()-Date.parse(proof.verified_at)<7*86400000)return {status:'recent',dir:target,verified_at:proof.verified_at};
  const checked=await verify({dir:target});if(checked.status!=='restored')return {status:'verification_failed',dir:target};
 }else{
  const existing=existsSync(partial);mkdirSync(partial,{recursive:true,mode:0o700});const pending=join(partial,'copy-source.json');
  if(existing&&!existsSync(pending)&&readdirSync(partial).length)throw Error('Unrecognized partial backup; preserved for review');
  if(existsSync(pending)&&JSON.parse(readFileSync(pending,'utf8')).manifest_sha256!==fingerprint)throw Error('Partial backup belongs to a different snapshot');
  durableWrite(pending,JSON.stringify({manifest_sha256:fingerprint})+'\n');
  for(const file of manifest.files){
   const from=resolve(source,file.path),to=resolve(partial,file.path);if(!from.startsWith(resolve(source)+'/')||!to.startsWith(partial+'/'))throw Error('Invalid snapshot path');
   if(existsSync(to)&&hash(to)===file.sha256)continue;
   mkdirSync(dirname(to),{recursive:true,mode:0o700});const temporary=to+'.copying';copyFileSync(from,temporary);syncPath(temporary);renameSync(temporary,to);syncPath(dirname(to));
  }
  durableWrite(join(partial,'manifest.json'),readFileSync(join(source,'manifest.json')));
  const checked=await verify({dir:partial});if(checked.status!=='restored')return {status:'verification_failed',dir:partial};
  renameSync(partial,target);syncPath(root);
 }
 const verified_at=new Date(now()).toISOString();durableWrite(join(target,'offdevice-verified.json'),JSON.stringify({source_manifest_sha256:fingerprint,volume_uuid:mounted.volumeUUID,verified_at},null,1)+'\n');
 const snapshots=readdirSync(root).filter(n=>/^research-\d{8}T\d{6}Z$/.test(n)).map(n=>{let m;try{m=JSON.parse(readFileSync(join(root,n,'manifest.json'),'utf8'))}catch{}return {name:n,at:Date.parse(m?.created_at)||0,verified:isVerified(join(root,n))}});
 const retention=backupRetention(snapshots);for(const old of retention.prune)rmSync(join(root,old),{recursive:true,force:true});syncPath(root);
 return {status:'ok',dir:target,verified_at,files:manifest.files.length,pruned:retention.prune};
}
