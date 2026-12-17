#!/usr/bin/env node
// Prepare exact reviewed SQL only. Never reads owner credentials or connects.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {lstatSync,readFileSync,writeFileSync} from 'node:fs';
import path from 'node:path';
import {verifyOperatingLedger} from './verify-ledger.mjs';
import {assertCandidateContract, assertFullVerification} from './verification-contract.mjs';

assert.deepEqual(process.argv.slice(2),['--prepare']);
const directory=path.dirname(new URL(import.meta.url).pathname);
const root='/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout';
const tree='83354a87855b9d3bcd562a200e237101bb899373';
const manifest=JSON.parse(readFileSync(path.join(root,'../candidate.json')));
assertCandidateContract(manifest);
assert.equal(manifest.tree,tree);assert.equal(manifest.status,'prepared');
execFileSync('git',['diff','--quiet'],{cwd:root});
execFileSync('git',['diff','--cached','--quiet',tree],{cwd:root});
assert.deepEqual(manifest.added_migrations,['20261013110000__desktop_ui_state_recovery.sql']);
const beforeFile=path.join(directory,'operating-ledger-before.json'),stat=lstatSync(beforeFile);
assert.ok(stat.isFile()&&!stat.isSymbolicLink()&&stat.uid===process.getuid()&&(stat.mode&0o777)===0o600);
const proof=verifyOperatingLedger(JSON.parse(readFileSync(beforeFile)),manifest.baseline,493);
assert.equal(manifest.migrations.length,494);
const forward=manifest.migrations.at(-1);
assert.equal(forward.version,'20261013110000');
const migration=readFileSync(path.join(root,'migrations',forward.name),'utf8');
assert.equal(createHash('sha384').update(migration).digest('hex'),forward.checksum);
const quote=value=>"'"+value.replaceAll("'","''")+"'";
const expected=manifest.baseline.map(row=>`(${row.version}::bigint,${quote(row.checksum)},true)`).join(',\n');
// Match SQLx's PostgreSQL advisory key: 0x3d32ad9e * CRC32/ISO-HDLC(database).
let crc=0xffffffff;
for(const byte of Buffer.from('hsm_company_os')) {crc^=byte;for(let i=0;i<8;i++)crc=(crc>>>1)^((crc&1)?0xedb88320:0);}
const lock=BigInt(0x3d32ad9e)*BigInt((crc^0xffffffff)>>>0);
const description=forward.name.slice(forward.name.indexOf('_')+1,-4).replaceAll('_',' ');
const sql=`-- ROOT REVIEW ONLY: exactly one candidate forward migration, no all-pending runner.
-- Expected final source tree ${tree}; SQL SHA384 ${forward.checksum}.
BEGIN;
SET LOCAL lock_timeout = '10s';
SET LOCAL statement_timeout = '60s';
SET LOCAL ROLE hsm_company_migration_owner;
SELECT pg_advisory_xact_lock(${lock});
LOCK TABLE public._sqlx_migrations IN ACCESS EXCLUSIVE MODE;
DO $baseline_guard$
BEGIN
 IF session_user <> 'company_migration_login' OR current_user <> 'hsm_company_migration_owner'
    OR current_database() <> 'hsm_company_os' OR inet_server_addr() <> '127.0.0.1'::inet
    OR inet_server_port() <> 5432 THEN
  RAISE EXCEPTION 'single-forward: unexpected operating login/role/database/server';
 END IF;
 IF (SELECT count(*) FROM public._sqlx_migrations) <> 493 THEN
  RAISE EXCEPTION 'single-forward: operating migration ledger must contain exactly 493 rows';
 END IF;
 IF EXISTS (
  WITH expected(version,checksum,success) AS (VALUES
${expected}
  ), observed AS (SELECT version,encode(checksum,'hex') AS checksum,success FROM public._sqlx_migrations)
  (SELECT * FROM expected EXCEPT SELECT * FROM observed)
  UNION ALL (SELECT * FROM observed EXCEPT SELECT * FROM expected)
 ) THEN RAISE EXCEPTION 'single-forward: unknown/changed/missing/failed applied migration'; END IF;
END
$baseline_guard$;
SELECT set_config('zeron.single_forward_started_at',clock_timestamp()::text,true);
${migration}
INSERT INTO public._sqlx_migrations(version,description,success,checksum,execution_time)
VALUES (${forward.version},${quote(description)},true,decode(${quote(forward.checksum)},'hex'),
 (extract(epoch FROM clock_timestamp()-current_setting('zeron.single_forward_started_at')::timestamptz)*1000000000)::bigint);
DO $after_guard$
BEGIN
 IF (SELECT count(*) FROM public._sqlx_migrations) <> 494
    OR NOT EXISTS (SELECT 1 FROM public._sqlx_migrations WHERE version=${forward.version}
      AND success AND checksum=decode(${quote(forward.checksum)},'hex')) THEN
  RAISE EXCEPTION 'single-forward: post-application ledger mismatch';
 END IF;
END
$after_guard$;
COMMIT;
`;
const sqlFile=path.join(directory,'sole-forward-20261013110000.sql');
writeFileSync(sqlFile,sql,{mode:0o600,flag:'wx'});
const receipt={schema:'zeron.sole_forward_preparation.v1',tree,baselineProof:proof,forwardVersion:forward.version,migrationFile:forward.name,migrationSha384:forward.checksum,sqlFile,sqlSha256:createHash('sha256').update(sql).digest('hex'),sqlxAdvisoryKey:lock.toString(),sqlxDescription:description,ownerCredentialsRead:false,operatingDatabaseConnected:false,operatingDatabaseMutated:false,applicationRun:false,requiredFullGate:'integration_verified exact C8 tree',rollback:'Before COMMIT, errors abort and connection close rolls transaction back; after COMMIT retain forward tables/ledger and history, no automatic down migration.'};
writeFileSync(path.join(directory,'sole-forward-preparation.json'),JSON.stringify(receipt,null,2)+'\n',{mode:0o600,flag:'wx'});
console.log(JSON.stringify(receipt,null,2));
