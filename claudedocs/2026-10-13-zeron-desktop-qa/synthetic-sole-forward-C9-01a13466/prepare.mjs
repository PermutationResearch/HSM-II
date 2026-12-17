import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync,writeFileSync} from 'node:fs';
import path from 'node:path';

const directory=path.dirname(new URL(import.meta.url).pathname);
const source='/Users/cno/hyper-stigmergic-morphogenesisII/scripts/company-os-integration-postgres.mjs';
const rollout='/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/private-rollout-C9-01a13466';
const sha=bytes=>createHash('sha256').update(bytes).digest('hex');
const original=readFileSync(source,'utf8');
const needle="    apply('upgrade migrations', 'integration_upgrade', manifest.migrations.filter(row => !baselineVersions.has(row.version)));";
assert.equal(original.split(needle).length,2,'exactly one upgrade apply seam is required');
const replacement=`    // Owned QA substitution ONLY: all initialization, baseline/fresh migrations,
    // acceptance checks, role bootstrap and cleanup stay byte-identical.
    const preparation = JSON.parse(readFileSync(${JSON.stringify(path.join(rollout,'sole-forward-preparation.json'))}, 'utf8'));
    const sourceSql = readFileSync(${JSON.stringify(path.join(rollout,'sole-forward-20261013110000.sql'))}, 'utf8');
    if (createHash('sha256').update(sourceSql).digest('hex') !== preparation.sqlSha256) throw new Error('owned sole-forward SQL changed');
    if (preparation.tree !== manifest.tree || preparation.forwardVersion !== '20261013110000') throw new Error('sole-forward source identity mismatch');
    const pending = manifest.migrations.filter(row => !baselineVersions.has(row.version));
    if (pending.length !== 1 || pending[0].version !== '20261013110000' || pending[0].checksum !== preparation.migrationSha384) throw new Error('sole-forward delta mismatch');
    const rawForward = readFileSync(join(checkout, 'migrations', pending[0].name), 'utf8');
    if (createHash('sha384').update(rawForward).digest('hex') !== pending[0].checksum || sourceSql.split(rawForward).length !== 2) throw new Error('raw migration bytes changed');
    const substitutions = [
      ["current_database() <> 'hsm_company_os'", "current_database() <> 'integration_upgrade'"],
      ['inet_server_port() <> 5432', 'inet_server_port() <> ' + port],
    ];
    let syntheticSql = sourceSql;
    for (const [before, after] of substitutions) {
      if (syntheticSql.split(before).length !== 2) throw new Error('ambiguous fixed guard substitution');
      syntheticSql = syntheticSql.replace(before, after);
    }
    if (!syntheticSql.includes("session_user <> 'company_migration_login'")) throw new Error('existing synthetic migration LOGIN guard changed');
    if (!syntheticSql.includes(rawForward)) throw new Error('guard transformation changed forward SQL');
    writeFileSync(join(logs, 'synthetic-sole-forward.sql'), syntheticSql, {mode:0o600});
    writeFileSync(join(logs, 'synthetic-sole-forward-transform.json'), JSON.stringify({
      originalSha256:preparation.sqlSha256,transformedSha256:createHash('sha256').update(syntheticSql).digest('hex'),
      substitutions:substitutions.map(([before,after])=>({before,after})),
      rawMigrationSha384:pending[0].checksum,baselineRows:manifest.baseline.length,
      login:'company_migration_login',credentialSource:'generated private cluster MIGRATION lane',
      operatingDatabaseConnected:false,ownerFallback:false,
    },null,2)+'\\n', {mode:0o600});
    // Use generated SCRAM credentials over TCP so address/port/login checks
    // execute, rather than letting Unix-socket NULL address bypass comparisons.
    execute('guarded sole-forward upgrade application',
      [join(pg,'psql'),'-Xq','-v','ON_ERROR_STOP=1','-U','company_migration_login','-d','integration_upgrade'],
      {input:syntheticSql,env:{...env,PGHOST:'127.0.0.1',PGPASSWORD:passwords.MIGRATION}});
    psql('guarded sole-forward SQLx bookkeeping', 'integration_upgrade',
      "BEGIN READ ONLY; SET LOCAL ROLE hsm_company_migration_owner; DO \\$bookkeeping\\$ BEGIN " +
      "IF (SELECT count(*) FROM public._sqlx_migrations) <> 494 OR NOT EXISTS (SELECT 1 FROM public._sqlx_migrations WHERE version=20261013110000 AND description=' desktop ui state recovery' AND success AND execution_time >= 0 AND checksum=decode('" + pending[0].checksum + "','hex')) THEN RAISE EXCEPTION 'synthetic sole-forward bookkeeping mismatch'; END IF; END \\$bookkeeping\\$; ROLLBACK;",
      'company_migration_login');`;
const transformed=original.replace(needle,replacement);
assert.equal(transformed.replace(replacement,needle),original,'only upgrade action may differ');
writeFileSync(path.join(directory,'driver.mjs'),transformed,{mode:0o600});
const provenance={schema:'zeron.synthetic_sole_forward_driver.v1',source,sourceSha256:sha(original),driverSha256:sha(transformed),changedSeam:'only apply(upgrade migrations, integration_upgrade, pending)',candidate:'/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5',expectedTree:'b108ff48856cdc253a8b63774a7cf7fbe08f905b',checks:'/private/tmp/zeron-candidate-api-acceptance-01a13466/C9-scaffolding/checks-C9.json',checksSha256:sha(readFileSync('/private/tmp/zeron-candidate-api-acceptance-01a13466/C9-scaffolding/checks-C9.json')),soleForwardSqlSha256:JSON.parse(readFileSync(path.join(rollout,'drafts/sole-forward-preparation.json'))).sqlSha256,fixedSubstitutions:['operating database→integration_upgrade','operating port5432→generated private high port'],login:'company_migration_login created by original synthetic role bootstrap (unchanged name)',preserved:['493 baseline checksum guard','raw forward SQL bytes','SQLx advisory/ledger locks','SQLx ledger bookkeeping','all8 standard checks','fresh schema apply','role bootstrap','private generated credentials','cleanup lifecycle'],clusterStarted:false,operatingStateTouched:false};
provenance.apiFixture='/private/tmp/zeron-candidate-api-acceptance-01a13466/C9-scaffolding/private-candidate-api-with-papercuts.mjs';
provenance.apiFixtureSha256=sha(readFileSync(provenance.apiFixture));
assert.equal(provenance.apiFixtureSha256,'79cfc0e7b596432caf5ac1c0f9da209e34dc8f08a6037a02197da508eb590297');
provenance.apiFixtureRepair='C9 reviewed own-company tenant-context revoke correction fixture79cfc0e7; original C7 fixtures and failures preserved separately';
writeFileSync(path.join(directory,'preparation.json'),JSON.stringify(provenance,null,2)+'\n',{mode:0o600});
console.log(JSON.stringify(provenance,null,2));
