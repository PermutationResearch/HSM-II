#!/usr/bin/env node
// Root-owned future read-only cutover step. Not run during config preparation.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, lstatSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";

const [mode, psqlArg, outputArg, ...extra] = process.argv.slice(2);
assert.ok(["catalog-readonly", "runtime-login", "runtime-capability"].includes(mode) && psqlArg && outputArg && extra.length === 0,
  "usage: inspect-operating-ledger-acl.mjs catalog-readonly|runtime-login|runtime-capability /absolute/psql /absolute/owned-QA-receipt.json");
assert.ok(path.isAbsolute(psqlArg) && path.isAbsolute(outputArg));
const psql = realpathSync(psqlArg);
assert.ok(lstatSync(psql).isFile() && (lstatSync(psql).mode & 0o111), "explicit psql must be executable");
const allowed = ["/private/tmp/zeron-private-rollout-01a13466/", "/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/private-rollout-01a13466/"];
assert.ok(allowed.some(prefix => outputArg.startsWith(prefix)) && outputArg.endsWith(".json"), "ledger receipt must remain in the owned QA artifact directory");
const parent = lstatSync(path.dirname(outputArg));
assert.ok(parent.isDirectory() && !parent.isSymbolicLink() && parent.uid === process.getuid());
assert.ok(!existsSync(outputArg), "refuse replacing an existing ledger receipt");
const laneName = mode === "catalog-readonly" ? "HSM_COMPANY_OS_READ_ONLY_DATABASE_URL" : "HSM_COMPANY_OS_DATABASE_URL";
const expectedLogin = mode === "catalog-readonly" ? "company_readonly_login" : "company_runtime_login";
let value;
for (const relative of [".env", "web/company-console/.env.local", ".env.br-bv.local"]) {
  const file = path.join("/Users/cno/hyper-stigmergic-morphogenesisII", relative);
  if (!existsSync(file)) continue;
  const stat = lstatSync(file);
  assert.ok(stat.isFile() && !stat.isSymbolicLink() && stat.uid === process.getuid() && [0o400, 0o600].includes(stat.mode & 0o777), "source env file must be private and owned");
  for (const line of readFileSync(file, "utf8").split("\n")) {
    const match = line.match(new RegExp(`^\\s*(?:export\\s+)?${laneName}=(.*)$`));
    if (!match) continue;
    let raw = match[1].trim();
    if (raw.startsWith("'")) { assert.ok(/^'[^']*'\s*(?:#.*)?$/.test(raw)); raw = raw.slice(1, raw.lastIndexOf("'")); }
    else if (raw.startsWith('"')) { assert.ok(/^"[^"`\\$]*"\s*(?:#.*)?$/.test(raw)); raw = raw.slice(1, raw.lastIndexOf('"')); }
    else { raw = raw.replace(/\s+#.*$/, ""); assert.ok(!/[\s`\\;'"<>|&$]/.test(raw)); }
    value = raw;
  }
}
assert.ok(value, "reviewed readonly connection is not configured");
const url = new URL(value);
assert.ok(["postgres:", "postgresql:"].includes(url.protocol));
assert.equal(url.hostname, "127.0.0.1");
assert.equal(url.port || "5432", "5432");
assert.equal(decodeURIComponent(url.pathname.slice(1)), "hsm_company_os");
assert.equal(decodeURIComponent(url.username), expectedLogin);
assert.equal(url.search, "", "unexpected readonly connection options require review");
const env = {
  PATH: "/usr/bin:/bin", HOME: "/Users/cno", LANG: "C", PGHOST: url.hostname,
  PGPORT: url.port || "5432", PGDATABASE: decodeURIComponent(url.pathname.slice(1)),
  PGUSER: decodeURIComponent(url.username), PGPASSWORD: decodeURIComponent(url.password),
  PGCONNECT_TIMEOUT: "5", PGOPTIONS: "-c default_transaction_read_only=on", PGAPPNAME: "zeron-readonly-cutover-inspection",
};
const catalog = `SELECT json_build_object(
 'schema','zeron.operating_migration_acl_catalog.v1',
 'database',current_database(),'login',session_user,'effectiveRole',current_user,
 'transactionReadOnly',current_setting('transaction_read_only'),
 'table',(SELECT json_build_object('owner',pg_get_userbyid(c.relowner),'acl',c.relacl::text,'rls',c.relrowsecurity,'forcedRls',c.relforcerowsecurity)
          FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relname='_sqlx_migrations'),
 'roles',(SELECT json_agg(json_build_object('name',r.rolname,'login',r.rolcanlogin,'inherit',r.rolinherit,'superuser',r.rolsuper,'bypassRls',r.rolbypassrls,'schemaUsage',has_schema_privilege(r.oid,'public','USAGE'),'ledgerSelect',has_table_privilege(r.oid,to_regclass('public._sqlx_migrations'),'SELECT'),'ledgerInsert',has_table_privilege(r.oid,to_regclass('public._sqlx_migrations'),'INSERT'),'ledgerUpdate',has_table_privilege(r.oid,to_regclass('public._sqlx_migrations'),'UPDATE'))) FROM pg_roles r WHERE r.rolname IN ('company_readonly_login','company_runtime_login','company_migration_login','hsm_company_readonly','hsm_company_runtime','hsm_company_migration_owner') OR r.oid=(SELECT relowner FROM pg_class WHERE oid=to_regclass('public._sqlx_migrations'))),
 'memberships',(SELECT json_agg(json_build_object('member',m.rolname,'role',r.rolname,'admin',a.admin_option,'inherit',a.inherit_option,'set',a.set_option)) FROM pg_auth_members a JOIN pg_roles m ON m.oid=a.member JOIN pg_roles r ON r.oid=a.roleid WHERE m.rolname IN ('company_readonly_login','company_runtime_login','company_migration_login'))
)::text;`;
const sql = mode === "catalog-readonly" ? `BEGIN READ ONLY; ${catalog} ROLLBACK;` :
 `BEGIN READ ONLY; ${mode === "runtime-capability" ? "SET LOCAL ROLE hsm_company_runtime;" : ""}
 SELECT json_build_object('schema','zeron.operating_runtime_ledger_probe.v1','login',session_user,'effectiveRole',current_user,'transactionReadOnly',current_setting('transaction_read_only'))::text;
 SELECT json_build_object('metadataRows',count(*))::text FROM public._sqlx_migrations;
 ROLLBACK;`;
const secrets=[value,url.href,decodeURIComponent(url.password)];
const redact=input=>secrets.reduce((text,secret)=>secret ? text.replaceAll(secret,'<redacted>') : text,String(input));
let result,exit=0,error;
try { result=execFileSync(psql,["-XqAt","--set=ON_ERROR_STOP=1"],{env,input:sql,encoding:"utf8",timeout:10000,maxBuffer:1024*1024}); }
catch(failure) { exit=failure.status??1;result=String(failure.stdout??'');error=redact(failure.stderr??'query failed'); }
const rows=result.trim().split('\n').filter(Boolean).map(line=>JSON.parse(line));
for(const row of rows){ if(row.login) assert.equal(row.login,expectedLogin);if(row.transactionReadOnly)assert.equal(row.transactionReadOnly,'on'); }
const receipt={schema:'zeron.operating_migration_acl_probe.v1',mode,expectedLogin,observedAt:new Date().toISOString(),exit,status:exit===0?'passed':'refused',rows,error,readOnly:true,ownerFallback:false,operatingDatabaseMutated:false};
writeFileSync(outputArg,JSON.stringify(receipt,null,2)+'\n',{mode:0o600,flag:'wx'});
console.log(JSON.stringify({receipt:outputArg,mode,login:expectedLogin,exit,status:receipt.status,readOnly:true,operatingDatabaseMutated:false}));
process.exitCode=exit===0?0:1;
