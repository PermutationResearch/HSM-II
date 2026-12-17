import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
const digest=bytes=>createHash('sha256').update(bytes).digest('hex');
const contractBytes=readFileSync(new URL('./reviewed-contract.json',import.meta.url));
assert.equal(digest(contractBytes),'e8dba2b5cad7e64bcc0c0ab03e5622e0cf8816fe30039dbd1abda8eef0893188','reviewed C9 provenance changed');
export const contract=JSON.parse(contractBytes);
export function declaredChecks(){
 for(const [file,hash] of [[contract.checksPath,contract.checksSha256],[contract.apiFixture,contract.apiFixtureSha256],[contract.papercutHelper,contract.papercutHelperSha256]]) assert.equal(digest(readFileSync(file)),hash,`reviewed input changed: ${file}`);
 const checks=JSON.parse(readFileSync(contract.checksPath)).checks;
 assert.equal(checks.length,8);assert.equal(checks.filter(row=>row.kind==='build').length,1);
 assert.equal(checks.filter(row=>row.kind==='runtime').length,7);
 assert.equal(new Set(checks.map(row=>row.name)).size,8);
 return checks;
}
export function assertCandidateContract(manifest){
 assert.equal(contract.reviewStatus,'reviewed','C9 applicability/provenance decision pending; provisional contract cannot authorize execution');
 assert.equal(manifest.schema,'hsm.integration_candidate.v1');assert.equal(manifest.status,'prepared');
 assert.equal(manifest.tree,contract.tree);assert.equal(manifest.base,contract.base);
 for(const key of ['picks','baseline','migrations','added_migrations']) assert.deepEqual(manifest[key],contract[key],`reviewed C9 ${key} differ`);
}
export function assertGateCoverage(gates,{synthetic=false}={}){
 assert.ok(Array.isArray(gates)&&gates.length>0&&gates.every(row=>row.status==='passed'),'all recorded integration gates must pass');
 const names=gates.map(row=>row.name);assert.equal(new Set(names).size,names.length,'duplicate gate receipts refused');
 const required=['fresh migrations','baseline migrations',synthetic?'guarded sole-forward upgrade application':'upgrade migrations','temporary cluster cleanup'];
 if(synthetic) required.push('guarded sole-forward SQLx bookkeeping');
 for(const check of declaredChecks()){
  required.push(`integration_fresh ${check.kind}: ${check.name}`);
  if(check.kind==='runtime')required.push(`integration_upgrade ${check.kind}: ${check.name}`);
 }
 for(const name of required)assert.ok(names.includes(name),`required gate missing: ${name}`);
}
export function assertFullVerification(verification,manifest){
 assertCandidateContract(manifest);
 assert.equal(verification.schema,'hsm.integration_verification.v1');assert.equal(verification.status,'integration_verified');
 assert.equal(verification.tree,contract.tree);assert.equal(verification.base,contract.base);assert.deepEqual(verification.picks,contract.picks);
 assert.ok(verification.finished_at);assert.deepEqual(verification.checks,declaredChecks(),'all eight exact configured checks are required');
 assertGateCoverage(verification.gates);
}
