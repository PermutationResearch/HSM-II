import assert from 'node:assert/strict';
import { runThelmaCollector } from '../research/workspace-monitor.mjs';
import {mkdtempSync,writeFileSync,utimesSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

let previous=[],calls=0;
const jobs={monitorStatus:()=>previous,recordMonitor:(product,status,report,error,checked_at)=>{previous=[{product,status,report,error,checked_at}];}};
const run=()=>{calls++;return {status:0,stdout:JSON.stringify({status:'no_due_decisions',entries:0})};};
const invalid=()=>({status:0,stdout:JSON.stringify({status:'no_eligible_decisions',entries:0,invalid_identities:208,valid_identities:0})});
assert.equal(runThelmaCollector({monitorStatus:()=>[],recordMonitor:(_p,status)=>assert.equal(status,'no_eligible_decisions')},{thelma:'ledger',thelmaPython:'python',thelmaOutcomes:'outcomes'},100000,invalid).status,'no_eligible_decisions');
assert.equal(runThelmaCollector(jobs,{thelma:'ledger',thelmaPython:'python',thelmaOutcomes:'outcomes'},100000,run).status,'no_due_decisions');
assert.equal(runThelmaCollector(jobs,{thelma:'ledger',thelmaPython:'python',thelmaOutcomes:'outcomes'},100300,run).status,'not_due');
assert.equal(calls,1,'the scheduled monitor does not repeatedly query the provider');
assert.equal(runThelmaCollector(jobs,{thelma:'ledger',thelmaPython:'python',thelmaOutcomes:'outcomes'},186400,run).status,'no_due_decisions');
assert.equal(calls,2);
for(const status of ['error','partial','catching_up','paused_low_disk']){
 previous=[{product:'thelma_collector',status,checked_at:200000}];const before=calls;
 assert.equal(runThelmaCollector(jobs,{thelma:'ledger',thelmaPython:'python',thelmaOutcomes:'outcomes'},203599,run).status,'not_due',`${status} is rate-limited`);
 assert.equal(runThelmaCollector(jobs,{thelma:'ledger',thelmaPython:'python',thelmaOutcomes:'outcomes'},203600,run).status,'no_due_decisions',`${status} retries after one hour`);
 assert.equal(calls,before+1);
}
const dir=mkdtempSync(join(tmpdir(),'thelma-cadence-')),ledger=join(dir,'ledger.json');
try{
 writeFileSync(ledger,'{}');utimesSync(ledger,100100,100100);previous=[{product:'thelma_collector',status:'no_due_decisions',checked_at:100000}];const before=calls;
 assert.equal(runThelmaCollector(jobs,{thelma:ledger,thelmaPython:'python',thelmaOutcomes:'outcomes'},100300,run).status,'no_due_decisions','a changed ledger triggers the next monitor cycle');
 assert.equal(runThelmaCollector(jobs,{thelma:ledger,thelmaPython:'python',thelmaOutcomes:'outcomes'},100600,run).status,'not_due','the same ledger version is not retried');assert.equal(calls,before+1);
 previous=[{product:'thelma_collector',status:'error',checked_at:100000}];assert.equal(runThelmaCollector(jobs,{thelma:ledger,thelmaPython:'python',thelmaOutcomes:'outcomes'},100300,run).status,'not_due','changed ledger does not bypass error backoff');
}finally{rmSync(dir,{recursive:true,force:true})}
