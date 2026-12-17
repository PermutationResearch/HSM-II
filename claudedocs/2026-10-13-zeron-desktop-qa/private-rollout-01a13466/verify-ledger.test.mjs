import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';

const module=process.env.ZERON_TEST_LEDGER_MODULE||new URL('./verify-ledger.mjs',import.meta.url).href;
const {verifyOperatingLedger}=await import(module);
const before=JSON.parse(readFileSync(new URL('./operating-ledger-before.json',import.meta.url)));
const candidate=JSON.parse(readFileSync('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/candidate.json'));
test('actual runtime LOGIN with explicit capability role verifies the 493-row baseline',()=>{
 assert.equal(verifyOperatingLedger(before,candidate.baseline,493).allVersionsAndChecksumsMatch,true);
});
test('synthetic post-forward receipt verifies exactly the 494-row candidate',()=>{
 const after=structuredClone(before),forward=candidate.migrations.at(-1);
 after.rows.push({version:forward.version,checksum:forward.checksum,success:true});
 assert.equal(verifyOperatingLedger(after,candidate.migrations,494).rows,494);
});
for(const [name,change] of [
 ['wrong login',r=>{r.login='company_readonly_login';}],
 ['wrong effective role',r=>{r.effectiveRole='hsm_company_migration_owner';}],
 ['writeable transaction',r=>{r.transactionReadOnly='off';}],
 ['unknown version',r=>{r.rows[0].version='20990101000000';}],
 ['duplicate version',r=>{r.rows[0].version=r.rows[1].version;}],
 ['checksum mismatch',r=>{r.rows[0].checksum='0'.repeat(96);}],
 ['failed migration',r=>{r.rows[0].success=false;}],
 ['missing row',r=>{r.rows.pop();}],
]) test(`refuse ${name} ledger receipt`,()=>{
 const receipt=structuredClone(before);change(receipt);
 assert.throws(()=>verifyOperatingLedger(receipt,candidate.baseline,493));
});
