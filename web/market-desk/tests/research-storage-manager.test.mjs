import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,existsSync,rmSync} from 'node:fs';
import {join} from 'node:path';import {tmpdir} from 'node:os';
import {backupResearch,verifyResearchBackup} from '../research/research-backup.mjs';
import {runStorageMaintenance} from '../research/research-storage-manager.mjs';
import {storagePlist} from '../research/install-research-storage.mjs';

test('unavailable external storage or failed copies never authorize local retention',async()=>{
 const home=mkdtempSync(join(tmpdir(),'storage-manager-'));let archived=false;
 try{
  writeFileSync(join(home,'research-storage-policy.json'),JSON.stringify({offdevice:{}}));
  const snapshots=[];for(let day=10;day<=12;day++){const made=backupResearch({home,now:()=>Date.UTC(2026,10,day),minFreeBytes:0});assert.equal((await verifyResearchBackup({dir:made.dir})).status,'restored');snapshots.push(made.dir)}
  const options={home,artifacts:async()=>{archived=true;return {status:'ok',archives:[]}}};
  assert.equal((await runStorageMaintenance({...options,inspect:()=>{throw Error('unplugged')}})).status,'unavailable');
  assert.equal((await runStorageMaintenance({...options,inspect:()=>({}),sync:async()=>({status:'verification_failed'})})).status,'verification_failed');
  assert.ok(snapshots.every(existsSync));assert.equal(archived,false);
  writeFileSync(join(home,'history-sentinel'),'keep all live history');
  const result=await runStorageMaintenance({...options,inspect:()=>({}),sync:async({source})=>({status:'ok',dir:join(home,'external',source.split('/').at(-1))})});
  assert.equal(result.status,'ok');assert.equal(existsSync(snapshots[0]),false);assert.ok(snapshots.slice(1).every(existsSync));assert.equal(existsSync(join(home,'history-sentinel')),true);assert.equal(archived,true);
 }finally{rmSync(home,{recursive:true,force:true})}
});
test('the independent storage schedule preserves the compatible reader and visible logs',()=>{
 const xml=storagePlist({home:'/Users/test',deskHome:'/Users/test/.market-desk',root:'/release/web/market-desk',node:'/bin/node',chatReader:'/reader/chat-memory.mjs'});
 assert.match(xml,/<integer>900<\/integer>/);assert.match(xml,/RESEARCH_BACKUP_CHAT_MEMORY/);assert.match(xml,/\/reader\/chat-memory.mjs/);assert.match(xml,/logs\/storage.log/);assert.doesNotMatch(xml,/workspace-monitor|dev\/null/);
});

test('an unavailable drive alert reports the restore-verification date across midnight',async()=>{
 const home=mkdtempSync(join(tmpdir(),'storage-alert-date-')),posted=[];
 try{writeFileSync(join(home,'research-storage-policy.json'),JSON.stringify({offdevice:{}}));const made=backupResearch({home,now:()=>Date.UTC(2026,10,15,22),minFreeBytes:0});assert.equal((await verifyResearchBackup({dir:made.dir})).status,'restored');const options={home,now:()=>Date.UTC(2026,10,16,12),notify:alert=>{posted.push(alert);return true},artifacts:async()=>({status:'recent',archives:[]})};await runStorageMaintenance({...options,inspect:()=>({}),sync:async()=>({status:'recent',dir:join(home,'external/snapshot'),verified_at:'2026-11-15T22:08:00Z'})});const state=JSON.parse(readFileSync(join(home,'research-storage-alerts.json'),'utf8'));assert.equal(state.research_offdevice_backup.last_good_at,Date.UTC(2026,10,15,22,8)/1000);await runStorageMaintenance({...options,inspect:()=>{throw Error('unplugged')}});assert.match(posted.at(-1).message,/2026-11-15 UTC/);assert.doesNotMatch(posted.at(-1).message,/2026-11-16 UTC/)}finally{rmSync(home,{recursive:true,force:true})}
});
