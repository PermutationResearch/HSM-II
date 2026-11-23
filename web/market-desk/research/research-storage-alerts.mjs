import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {durableWrite} from '../../research/core/durable-file.mjs';
import {notifyMac} from './monitor-alerts.mjs';
const GOOD=new Set(['ok','recent']);
export function storageAlert({product,status,verifiedAt=null},previous={}){
 const healthy=GOOD.has(status),state={healthy,last_good_at:healthy?(verifiedAt??previous.last_good_at??null):(previous.last_good_at??null)};
 if(previous.healthy===healthy||healthy&&previous.healthy===undefined)return {state,alert:null};
 const label=product==='research_offdevice_backup'?'Off-device research backup':product==='research_artifact_retention'?'Research build archival':'Research backup';
 const age=state.last_good_at?` Last verified copy: ${new Date(state.last_good_at*1000).toISOString().slice(0,10)} UTC.`:' No verified copy is recorded.';
 return {state,alert:{title:healthy?`${label} recovered`:`${label} needs attention`,message:healthy?'Verified backup protection is working again.':`${status==='skipped_low_disk'?'Not enough free disk space.':status==='unavailable'?'The configured backup volume is unavailable.':product==='research_artifact_retention'?'Cold build archival did not complete; local sources were preserved.':'The latest backup did not complete verification.'}${age}`}};
}
export function alertStorage(home,report,notify=notifyMac){
 const path=join(home,'research-storage-alerts.json');let saved={};try{saved=JSON.parse(readFileSync(path,'utf8'))}catch{}
 const result=storageAlert(report,saved[report.product]);
 if(result.alert&&!notify(result.alert))return {posted:false,alert:result.alert};
 saved[report.product]=result.state;try{durableWrite(path,JSON.stringify(saved,null,1)+'\n')}catch{return {posted:!!result.alert,alert:result.alert,state_saved:false}}
 return {posted:!!result.alert,alert:result.alert};
}
