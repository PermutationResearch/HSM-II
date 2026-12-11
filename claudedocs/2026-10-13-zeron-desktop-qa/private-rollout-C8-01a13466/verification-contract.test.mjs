import test from 'node:test';import assert from 'node:assert/strict';
import {contract,declaredChecks,assertFullVerification,assertCandidateContract} from './verification-contract.mjs';
const candidate=()=>({...structuredClone(contract),schema:'hsm.integration_candidate.v1',status:'prepared'});
function receipt(){
 const checks=declaredChecks();
 const gates=['fresh migrations','baseline migrations','upgrade migrations','temporary cluster cleanup'].map(name=>({name,status:'passed'}));
 for(const check of checks)for(const db of ['integration_fresh',...(check.kind==='runtime'?['integration_upgrade']:[])]) gates.push({name:`${db} ${check.kind}: ${check.name}`,status:'passed'});
 return {schema:'hsm.integration_verification.v1',status:'integration_verified',tree:contract.tree,base:contract.base,picks:contract.picks,checks,finished_at:'2030-01-01T00:00:00Z',gates};
}
test('complete exact C8 contract accepts a synthetic full receipt',()=>assert.doesNotThrow(()=>assertFullVerification(receipt(),candidate())));
for(const [name,mutate] of [
 ['old C7 tree',r=>{r.tree='586a7c7c5b53ca9ec3781624b30b68c831702a0e';}],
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
