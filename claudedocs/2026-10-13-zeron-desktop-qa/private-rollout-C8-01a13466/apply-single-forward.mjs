#!/usr/bin/env node
// Root's future explicit application seam; never invoked during preparation.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync,lstatSync,readFileSync,realpathSync,writeFileSync} from 'node:fs';
import path from 'node:path';
import {verifyOperatingLedger} from './verify-ledger.mjs';
import {assertCandidateContract, assertFullVerification, assertGateCoverage} from './verification-contract.mjs';

const [mode,psqlArg,...extra]=process.argv.slice(2);
assert.ok(mode==='--apply-forward'&&path.isAbsolute(psqlArg||'')&&extra.length===0,
 'usage: apply-single-forward.mjs --apply-forward /absolute/psql (root only after full gates and maintenance boundary)');
const tree='83354a87855b9d3bcd562a200e237101bb899373';
const root='/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout';
const directory=path.dirname(new URL(import.meta.url).pathname);
for(const name of ['sole-forward-application.json','sole-forward-application.log']) {
 assert.ok(!existsSync(path.join(directory,name)),'prior application artifact exists; inspect it and fresh ledger before any retry');
}
function readPrivate(file) {
 const stat=lstatSync(file);assert.ok(stat.isFile()&&!stat.isSymbolicLink()&&stat.uid===process.getuid()&&[0o400,0o600].includes(stat.mode&0o777));
 return readFileSync(file,'utf8');
}
const manifest=JSON.parse(readPrivate(path.join(root,'../candidate.json')));
const verification=JSON.parse(readPrivate(path.join(root,'../verification.json')));
assertCandidateContract(manifest);assertFullVerification(verification,manifest);
assert.equal(manifest.tree,tree);assert.equal(manifest.status,'prepared');
assert.equal(verification.schema,'hsm.integration_verification.v1');
assert.equal(verification.tree,tree);assert.equal(verification.status,'integration_verified');
assert.equal(verification.base,manifest.base);assert.deepEqual(verification.picks,manifest.picks);
assert.ok(verification.finished_at&&verification.gates.length>0&&verification.gates.every(g=>g.status==='passed'));
execFileSync('git',['diff','--quiet'],{cwd:root});execFileSync('git',['diff','--cached','--quiet',tree],{cwd:root});
verifyOperatingLedger(JSON.parse(readPrivate(path.join(directory,'operating-ledger-before.json'))),manifest.baseline,493);
const preparation=JSON.parse(readPrivate(path.join(directory,'sole-forward-preparation.json')));
assert.equal(preparation.tree,tree);assert.equal(preparation.forwardVersion,'20261013110000');
const sqlFile=path.join(directory,'sole-forward-20261013110000.sql');
assert.equal(preparation.sqlFile,sqlFile);
assert.equal(createHash('sha256').update(readPrivate(sqlFile)).digest('hex'),preparation.sqlSha256);
const migration=manifest.migrations.find(row=>row.version==='20261013110000');
assert.equal(migration.checksum,preparation.migrationSha384);
assert.equal(createHash('sha384').update(readFileSync(path.join(root,'migrations',migration.name))).digest('hex'),migration.checksum);
const psql=realpathSync(psqlArg);assert.ok(lstatSync(psql).isFile()&&(lstatSync(psql).mode&0o111));

const syntheticDirectory='/private/tmp/zeron-synthetic-sole-forward-C8-01a13466';
const synthetic=JSON.parse(readPrivate(path.join(syntheticDirectory,'result/receipt.json')));
const syntheticPreparation=JSON.parse(readFileSync(path.join(syntheticDirectory,'preparation.json')));
assert.equal(synthetic.tree,tree);assert.equal(synthetic.status,'passed');
assert.equal(synthetic.driverSha256,syntheticPreparation.driverSha256);assert.equal(syntheticPreparation.expectedTree,tree);
assert.equal(syntheticPreparation.soleForwardSqlSha256,preparation.sqlSha256);
assertGateCoverage(synthetic.gates,{synthetic:true});
// No owner connection is read until all immutable source/verification gates pass.
let value;
for(const relative of ['.env','web/company-console/.env.local','.env.br-bv.local']) {
 const file=path.join('/Users/cno/hyper-stigmergic-morphogenesisII',relative);
 let content;try{content=readPrivate(file);}catch(error){if(error.code==='ENOENT')continue;throw error;}
 for(const line of content.split('\n')) {
  const match=line.match(/^\s*(?:export\s+)?HSM_COMPANY_OS_MIGRATION_DATABASE_URL=(.*)$/);if(!match)continue;
  let raw=match[1].trim();
  if(raw.startsWith("'")){assert.ok(/^'[^']*'\s*(?:#.*)?$/.test(raw));raw=raw.slice(1,raw.lastIndexOf("'"));}
  else if(raw.startsWith('"')){assert.ok(/^"[^"`\\$]*"\s*(?:#.*)?$/.test(raw));raw=raw.slice(1,raw.lastIndexOf('"'));}
  else{raw=raw.replace(/\s+#.*$/,'');assert.ok(!/[\s`\\;'"<>|&$]/.test(raw));}
  value=raw;
 }
}
assert.ok(value,'explicit operating migration LOGIN connection is required; no runtime/admin fallback');
const url=new URL(value);assert.ok(['postgres:','postgresql:'].includes(url.protocol));
assert.equal(url.hostname,'127.0.0.1');assert.equal(url.port||'5432','5432');
assert.equal(decodeURIComponent(url.pathname.slice(1)),'hsm_company_os');
assert.equal(decodeURIComponent(url.username),'company_migration_login');assert.equal(url.search,'');
const env={PATH:'/usr/bin:/bin',HOME:'/Users/cno',LANG:'C',PGHOST:url.hostname,PGPORT:url.port||'5432',PGDATABASE:decodeURIComponent(url.pathname.slice(1)),PGUSER:decodeURIComponent(url.username),PGPASSWORD:decodeURIComponent(url.password),PGCONNECT_TIMEOUT:'5',PGAPPNAME:'zeron-sole-forward-20261013110000'};
const receipt={schema:'zeron.sole_forward_application.v1',tree,forwardVersion:migration.version,sqlSha256:preparation.sqlSha256,startedAt:new Date().toISOString(),status:'running'};
let output='';
try {output=execFileSync(psql,['-XqAt','--set=ON_ERROR_STOP=1','--file='+sqlFile],{env,encoding:'utf8',timeout:70_000,maxBuffer:1024*1024});receipt.status='applied';}
catch(error){receipt.status='failed';receipt.exit=error.status??null;output=String(error.stdout??'')+String(error.stderr??'');}
receipt.finishedAt=new Date().toISOString();
writeFileSync(path.join(directory,'sole-forward-application.json'),JSON.stringify(receipt,null,2)+'\n',{mode:0o600,flag:'wx'});
writeFileSync(path.join(directory,'sole-forward-application.log'),output,{mode:0o600,flag:'wx'});
console.log(JSON.stringify(receipt));
if(receipt.status!=='applied')process.exit(1);
