import test from 'node:test';import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';import {createHash} from 'node:crypto';
import {contract,declaredChecks,assertFullVerification,assertCandidateContract,assertFixtureHashes} from './verification-contract.mjs';
const candidate=()=>({...structuredClone(contract),schema:'hsm.integration_candidate.v1',status:'prepared'});
function receipt(){
 const checks=declaredChecks();
 const gates=['fresh migrations','baseline migrations','upgrade migrations','temporary cluster cleanup'].map(name=>({name,status:'passed'}));
 for(const check of checks)for(const db of ['integration_fresh',...(check.kind==='runtime'?['integration_upgrade']:[])]) gates.push({name:`${db} ${check.kind}: ${check.name}`,status:'passed'});
 return {schema:'hsm.integration_verification.v1',status:'integration_verified',tree:contract.tree,base:contract.base,picks:contract.picks,checks,finished_at:'2030-01-01T00:00:00Z',gates};
}
test('complete exact C9 contract accepts a synthetic full receipt',()=>assert.doesNotThrow(()=>assertFullVerification(receipt(),candidate())));
for(const [name,mutate] of [
 ['old C8 tree',r=>{r.tree='83354a87855b9d3bcd562a200e237101bb899373';}],
 ['missing packaged eighth check',r=>{r.checks=r.checks.slice(0,7);}],
 ['missing upgrade packaged gate',r=>{r.gates=r.gates.filter(g=>!g.name.startsWith('integration_upgrade runtime: packaged'));}],
 ['missing upgrade Papercut gate',r=>{r.gates=r.gates.filter(g=>!g.name.startsWith('integration_upgrade runtime: signed worker'));}],
 ['modified command argv',r=>{r.checks=structuredClone(r.checks);r.checks[7].argv=['true'];}],
 ['failed unrelated gate',r=>{r.gates.push({name:'other',status:'failed'});}],
 ['duplicate receipt',r=>{r.gates.push({...r.gates[0]});}],
 ['changed picks',r=>{r.picks=r.picks.slice(0,-1);}],
 ['unfinished verification',r=>{delete r.finished_at;}],
])test(`refuses ${name}`,()=>{const r=receipt();mutate(r);assert.throws(()=>assertFullVerification(r,candidate()));});
test('refuses changed baseline migration identity',()=>{const c=candidate();c.baseline[0].checksum='00';assert.throws(()=>assertCandidateContract(c));});

function actualHashes(){const sha=file=>createHash('sha256').update(readFileSync(file)).digest('hex');return {api:sha(contract.apiFixture),helper:sha(contract.papercutHelper),checks:sha(contract.checksPath)};}
test('reviewed corrected fixture and unchanged helper/config hashes are accepted',()=>assert.doesNotThrow(()=>assertFixtureHashes(actualHashes())));
test('the original123 fixture hash cannot authorize the corrected revoke fixture',()=>{
 const hashes=actualHashes();hashes.api='123a91d0ccf03474bf7605ea2fac04d4aeada57ce67d06644c99dbcb4043d9eb';
 assert.throws(()=>assertFixtureHashes(hashes),/API fixture changed/);
});
test('actual failed final-revoke verification cannot authorize the forward transaction',()=>{
 const failed=JSON.parse(readFileSync('/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/candidate-api-delivery-01a13466/C9/scaffolding/standard-attempt1-failed.json'));
 assert.equal(failed.status,'failed');assert.equal(failed.tree,contract.tree);
 assert.throws(()=>assertFullVerification(failed,candidate()));
});
