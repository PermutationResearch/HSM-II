import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync,lstatSync,mkdirSync,readFileSync,writeFileSync} from 'node:fs';
import path from 'node:path';

const [mode,...extra]=process.argv.slice(2);
assert.ok(['--plan','--run'].includes(mode)&&extra.length===0);
const directory=path.dirname(new URL(import.meta.url).pathname);
const preparation=JSON.parse(readFileSync(path.join(directory,'preparation.json')));
const candidate=preparation.candidate,checkout=path.join(candidate,'checkout');
const manifest=JSON.parse(readFileSync(path.join(candidate,'candidate.json')));
assert.equal(manifest.tree,preparation.expectedTree);assert.equal(manifest.status,'prepared');
const sha=file=>createHash('sha256').update(readFileSync(file)).digest('hex');
assert.equal(sha(preparation.source),preparation.sourceSha256,'standard driver changed; reprepare owned copy');
assert.equal(sha(path.join(directory,'driver.mjs')),preparation.driverSha256);
assert.equal(sha(preparation.checks),preparation.checksSha256,'standard checks changed');
assert.equal(sha(preparation.apiFixture),preparation.apiFixtureSha256,'approved public API fixture changed');
const checks=JSON.parse(readFileSync(preparation.checks)).checks;
assert.equal(checks.length,7);assert.ok(checks.some(row=>row.kind==='build')&&checks.some(row=>row.kind==='runtime'));
function assertUnchanged(){
 execFileSync('git',['diff','--quiet'],{cwd:checkout});
 execFileSync('git',['diff','--cached','--quiet',preparation.expectedTree],{cwd:checkout});
 assert.ok(!existsSync(path.join(checkout,'.env')),'operating .env must remain absent during synthetic API tests');
}
assertUnchanged();
const verificationPath=path.join(candidate,'verification.json');
const verified=existsSync(verificationPath)?JSON.parse(readFileSync(verificationPath)):undefined;
const ready=verified?.status==='integration_verified'&&verified.tree===manifest.tree&&verified.gates.length>0&&verified.gates.every(g=>g.status==='passed');
if(mode==='--plan'){
 console.log(JSON.stringify({schema:'zeron.synthetic_sole_forward_plan.v1',...preparation,standardVerification:verified?.status??'absent',standardFullGatePassed:ready,releaseRequired:'root/admission explicit release after actual API compiler and standard full gates',runCommand:'HSM_SYNTHETIC_SOLE_FORWARD_RELEASE=after-standard-C7-gates node '+path.join(directory,'run.mjs')+' --run',clusterStarted:false},null,2));
} else {
 assert.equal(process.env.HSM_SYNTHETIC_SOLE_FORWARD_RELEASE,'after-standard-C7-gates','root/admission release is required');
 assert.ok(ready,'actual standard final C7 integration_verified gates must complete first');
 assert.equal(verified.base,manifest.base);assert.deepEqual(verified.picks,manifest.picks);
 const freeKiB=Number(execFileSync('/bin/df',['-k','/'],{encoding:'utf8'}).trim().split('\n').at(-1).trim().split(/\s+/)[3]);
 assert.ok(Number.isFinite(freeKiB)&&freeKiB>=800*1024,'800MiB free required before synthetic cluster; no heavy compiler overlap');
 const out=path.join(directory,'result');assert.ok(!existsSync(out),'refuse replacing a prior synthetic run');mkdirSync(out,{mode:0o700});
 const receipt={schema:'zeron.synthetic_sole_forward_verification.v1',tree:manifest.tree,driverSha256:preparation.driverSha256,status:'running',gates:[],startedAt:new Date().toISOString(),operatingStateTouched:false};
 const save=()=>writeFileSync(path.join(out,'receipt.json'),JSON.stringify(receipt,null,2)+'\n',{mode:0o600});save();
 try{
  process.env.HSM_TEST_PG_BIN='/opt/homebrew/opt/postgresql@16/bin';
  const {verifyPostgres}=await import('./driver.mjs');
  await verifyPostgres({checkout,out,manifest,checks,assertUnchanged,gate:entry=>{receipt.gates.push(entry);save();}});
  assertUnchanged();receipt.status='passed';receipt.finishedAt=new Date().toISOString();save();console.log(JSON.stringify(receipt));
 }catch(error){receipt.status='failed';receipt.error=error.message;receipt.finishedAt=new Date().toISOString();save();throw error;}
}
