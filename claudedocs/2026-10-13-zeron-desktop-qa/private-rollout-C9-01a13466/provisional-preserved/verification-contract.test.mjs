import test from 'node:test';import assert from 'node:assert/strict';
import {contract,declaredChecks,assertCandidateContract,assertFullVerification} from './verification-contract.mjs';
const candidate=()=>({...structuredClone(contract),schema:'hsm.integration_candidate.v1',status:'prepared'});
test('provisional C9 plan pins exactly eight declared checks and fixture hashes',()=>{
 const checks=declaredChecks();assert.equal(checks.length,8);assert.equal(checks.filter(c=>c.kind==='runtime').length,7);
 assert.equal(contract.reviewStatus,'provisional_not_authorizing');
});
test('provisional inputs cannot authorize an otherwise matching prepared C9 candidate',()=>{
 assert.throws(()=>assertCandidateContract(candidate()),/decision pending/);
});
test('provisional inputs cannot authorize even an all-passed synthetic verification receipt',()=>{
 const checks=declaredChecks();
 const gates=['fresh migrations','baseline migrations','upgrade migrations','temporary cluster cleanup'].map(name=>({name,status:'passed'}));
 for(const check of checks)for(const db of ['integration_fresh',...(check.kind==='runtime'?['integration_upgrade']:[])])gates.push({name:`${db} ${check.kind}: ${check.name}`,status:'passed'});
 const receipt={schema:'hsm.integration_verification.v1',status:'integration_verified',tree:contract.tree,base:contract.base,picks:contract.picks,checks,gates,finished_at:'2030-01-01T00:00:00Z'};
 assert.throws(()=>assertFullVerification(receipt,candidate()),/decision pending/);
});
