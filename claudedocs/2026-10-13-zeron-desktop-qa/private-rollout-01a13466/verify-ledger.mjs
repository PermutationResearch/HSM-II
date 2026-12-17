import assert from 'node:assert/strict';

export function verifyOperatingLedger(receipt, expected, count) {
 assert.equal(receipt.schema,'zeron.operating_migration_ledger.v1');
 assert.equal(receipt.login,'company_runtime_login');
 assert.equal(receipt.effectiveRole,'hsm_company_runtime');
 assert.equal(receipt.database,'hsm_company_os');
 assert.ok(['127.0.0.1','127.0.0.1/32'].includes(receipt.serverAddress));
 assert.equal(receipt.serverPort,5432);
 assert.equal(receipt.transactionReadOnly,'on');
 assert.equal(receipt.query,'BEGIN READ ONLY; SET LOCAL ROLE hsm_company_runtime; selected public._sqlx_migrations; ROLLBACK');
 assert.ok(Number.isFinite(Date.parse(receipt.observedAt)),'ledger observation time required');
 assert.equal(expected.length,count,'unexpected candidate ledger size');
 const versions=new Map(expected.map(row=>[String(row.version),row.checksum]));
 assert.equal(versions.size,count,'duplicate expected migration version');
 const observed=new Set();
 assert.equal(receipt.rows.length,count,'wrong operating ledger row count');
 for(const row of receipt.rows) {
  const version=String(row.version);
  assert.ok(!observed.has(version),`duplicate operating migration version: ${version}`);
  observed.add(version);
  assert.ok(versions.has(version),`unknown operating migration version: ${version}`);
  assert.equal(row.success,true,`operating migration unsuccessful: ${version}`);
  assert.equal(row.checksum,versions.get(version),`operating migration checksum mismatch: ${version}`);
 }
 return {rows:count,login:receipt.login,effectiveRole:receipt.effectiveRole,readOnly:true,allVersionsAndChecksumsMatch:true};
}
