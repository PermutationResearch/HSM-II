// Separate from the five-minute market collector: copying cold artifacts must not delay recorded samples.
import {existsSync,readFileSync,readdirSync,rmSync,lstatSync} from 'node:fs';
import {join,dirname} from 'node:path';import {pathToFileURL} from 'node:url';
import {backupRetention} from './research-backup-retention.mjs';
import {verifiedInventory,verifyResearchBackup} from './research-backup.mjs';
import {syncOffdeviceBackup,inspectBackupDestination} from './research-offdevice-backup.mjs';
import {retainArtifacts} from './research-artifact-retention.mjs';
import {alertStorage} from './research-storage-alerts.mjs';
import {durableWrite,syncPath} from '../../research/core/durable-file.mjs';
import {capLog} from './monitor-alerts.mjs';
export async function runStorageMaintenance({home,jobs,force=false,now=()=>Date.now(),inspect=inspectBackupDestination,sync=syncOffdeviceBackup,artifacts=retainArtifacts,notify}){
 const at=Math.floor(now()/1000),record=(product,status,report)=>{jobs?.recordMonitor(product,status,report,null,at);if(!process.env.NODE_TEST_CONTEXT||notify)alertStorage(home,{product,status,verifiedAt:status==='ok'||status==='recent'?(Number.isFinite(Date.parse(report?.verified_at))?Math.floor(Date.parse(report.verified_at)/1000):at):null},notify);return {status,...report}};
 let policy;try{policy=JSON.parse(readFileSync(join(home,'research-storage-policy.json'),'utf8'))}catch{return {status:'not_configured'}}
 if(!policy.offdevice)return {status:'not_configured'};
 try{inspect(policy.offdevice)}catch{return record('research_offdevice_backup','unavailable',{})}
 const root=join(home,'research-backups'),copies=[];
 if(!existsSync(root))return record('research_offdevice_backup','source_not_verified',{});
 for(const name of readdirSync(root).filter(n=>/^research-\d{8}T\d{6}Z$/.test(n)).sort()){
  const source=join(root,name);if(lstatSync(source).isSymbolicLink()||!verifiedInventory(source))continue;
  const result=await sync({home,source,config:policy.offdevice,verify:verifyResearchBackup,isVerified:verifiedInventory,inspect,now});copies.push(result);
  if(!['ok','recent'].includes(result.status))return record('research_offdevice_backup',result.status,{copies});
 }
 if(!copies.length)return record('research_offdevice_backup','source_not_verified',{});
 record('research_offdevice_backup','ok',{copies,verified_at:copies.at(-1).verified_at});
 // The external vault holds the full 7-daily / 4-weekly policy. Keep two recent local days for fast recovery.
 const local=readdirSync(root).filter(n=>/^research-\d{8}T\d{6}Z$/.test(n)).map(name=>{let m;try{m=JSON.parse(readFileSync(join(root,name,'manifest.json'),'utf8'))}catch{}return {name,at:Date.parse(m?.created_at)||0,verified:verifiedInventory(join(root,name))}}),localPlan=backupRetention(local,{daily:2,weekly:0});
 for(const name of localPlan.prune)rmSync(join(root,name),{recursive:true,force:true});syncPath(root);
 let archived;try{archived=await artifacts({home,archiveRoot:join(dirname(copies.at(-1).dir),'artifact-archives'),force,now});record('research_artifact_retention',archived.status,{archives:archived.archives})}catch(error){record('research_artifact_retention','error',{});archived={status:'error',error:String(error.message).slice(0,300)}}
 const result={status:archived.status==='error'?'partial':'ok',checked_at:at,offdevice:copies,local_retention:localPlan,artifacts:archived};durableWrite(join(home,'research-storage-status.json'),JSON.stringify(result,null,1)+'\n');return result;
}
if(import.meta.url===pathToFileURL(process.argv[1]??'').href){const {deskHome}=await import('../desk-home.mjs'),{createResearchJobs}=await import('../research-jobs.mjs');const home=deskHome();capLog(join(home,'logs/storage.log'));const jobs=createResearchJobs({dbPath:join(home,'research.sqlite'),storePath:join(home,'harness.sqlite')});try{const result=await runStorageMaintenance({home,jobs,force:process.argv.includes('--force')});console.log(JSON.stringify(result));if(!['ok','recent'].includes(result.status))process.exitCode=1}catch(error){if(!process.env.NODE_TEST_CONTEXT)alertStorage(home,{product:'research_offdevice_backup',status:'error'});console.error(String(error.message));process.exitCode=1}finally{await jobs.close()}}
