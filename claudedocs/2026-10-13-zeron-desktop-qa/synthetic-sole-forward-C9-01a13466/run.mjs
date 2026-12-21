import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync,mkdirSync,readFileSync,writeFileSync} from 'node:fs';
import path from 'node:path';
import {assertCandidateContract,assertFullVerification,assertGateCoverage,declaredChecks,contract} from '/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/private-rollout-C9-01a13466/verification-contract.mjs';
const [mode,...extra]=process.argv.slice(2);assert.ok(['--plan','--run'].includes(mode)&&extra.length===0);
const directory=path.dirname(new URL(import.meta.url).pathname);
const preparation=JSON.parse(readFileSync(path.join(directory,'preparation.json')));
const candidate=preparation.candidate,checkout=path.join(candidate,'checkout');
const manifest=JSON.parse(readFileSync(path.join(candidate,'candidate.json')));
const sha=file=>createHash('sha256').update(readFileSync(file)).digest('hex');
assert.equal(sha(preparation.source),preparation.sourceSha256,'standard driver changed');
assert.equal(sha(path.join(directory,'driver.mjs')),preparation.driverSha256);
assert.equal(sha(preparation.checks),preparation.checksSha256);assert.equal(sha(preparation.apiFixture),preparation.apiFixtureSha256);
const checks=declaredChecks();assert.deepEqual(checks,JSON.parse(readFileSync(preparation.checks)).checks);
const verificationPath=path.join(candidate,'verification.json');
const verified=existsSync(verificationPath)?JSON.parse(readFileSync(verificationPath)):undefined;
let ready=false;try{assertFullVerification(verified,manifest);ready=true;}catch{}
function assertResourceFloor(){
 const freeKiB=Number(execFileSync('/bin/df',['-k','/'],{encoding:'utf8'}).trim().split('\n').at(-1).trim().split(/\s+/)[3]);
 assert.ok(Number.isFinite(freeKiB)&&freeKiB>=2.5*1024*1024,'parent2.5GiB floor required; abort with owned cleanup if resource floor is crossed');
}
function assertUnchanged(){
 assertCandidateContract(manifest);assertResourceFloor();
 execFileSync('git',['diff','--quiet'],{cwd:checkout});execFileSync('git',['diff','--cached','--quiet',preparation.expectedTree],{cwd:checkout});
 assert.ok(!existsSync(path.join(checkout,'.env')),'operating .env must be absent during synthetic tests');
}
if(mode==='--plan'){
 console.log(JSON.stringify({...preparation,status:'reviewed_supported_C9_plan_only',reviewStatus:contract.reviewStatus,limitations:contract.limitations,actualCandidateTree:manifest.tree,C9OfficialPrepared:manifest.tree===preparation.expectedTree,standardVerification:verified?.status??'absent',standardFullGatePassed:ready,resourceFloorGiB:2.5,checkCount:checks.length,requiredChecks:checks,releaseRequired:'root/admission release after full exact C9 gates; no heavy overlap',runCommand:'HSM_SYNTHETIC_SOLE_FORWARD_RELEASE=after-standard-C9-gates node '+path.join(directory,'run.mjs')+' --run',clusterStarted:false,operatingStateTouched:false},null,2));
}else{
 assert.equal(process.env.HSM_SYNTHETIC_SOLE_FORWARD_RELEASE,'after-standard-C9-gates','explicit root release required');
 assertUnchanged();assertFullVerification(verified,manifest);
 const rollout='/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/private-rollout-C9-01a13466';
 const sqlReceipt=JSON.parse(readFileSync(path.join(rollout,'sole-forward-preparation.json')));
 assert.equal(sqlReceipt.tree,manifest.tree);assert.equal(sqlReceipt.sqlSha256,preparation.soleForwardSqlSha256);
 assert.equal(sha(path.join(rollout,'sole-forward-20261013110000.sql')),preparation.soleForwardSqlSha256,'officially prepared SQL required before cluster');

 assertResourceFloor();
 const out=path.join(directory,'result');assert.ok(!existsSync(out),'refuse replacing prior run');mkdirSync(out,{mode:0o700});
 const receipt={schema:'zeron.synthetic_sole_forward_verification.v1',tree:manifest.tree,driverSha256:preparation.driverSha256,status:'running',runnerPid:process.pid,gates:[],checks,startedAt:new Date().toISOString(),operatingStateTouched:false};
 const save=()=>writeFileSync(path.join(out,'receipt.json'),JSON.stringify(receipt,null,2)+'\n',{mode:0o600});save();
 try{
  process.env.HSM_TEST_PG_BIN='/opt/homebrew/opt/postgresql@16/bin';const {verifyPostgres}=await import('./driver.mjs');
  await verifyPostgres({checkout,out,manifest,checks,assertUnchanged,gate:entry=>{receipt.gates.push(entry);save();console.log(JSON.stringify({gate:entry.name,status:entry.status,pid:process.pid}));}});
  assertUnchanged();assertGateCoverage(receipt.gates,{synthetic:true});receipt.status='passed';receipt.finishedAt=new Date().toISOString();save();console.log(JSON.stringify(receipt));
 }catch(error){receipt.status='failed';receipt.error=error.message;receipt.finishedAt=new Date().toISOString();save();throw error;}
}
