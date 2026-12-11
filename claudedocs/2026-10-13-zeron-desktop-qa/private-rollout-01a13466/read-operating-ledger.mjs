#!/usr/bin/env node
// Root-owned future read-only cutover step. Not run during config preparation.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, lstatSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";

const [mode, psqlArg, outputArg, ...extra] = process.argv.slice(2);
assert.ok(mode === "--read-ledger" && psqlArg && outputArg && extra.length === 0,
  "usage: read-operating-ledger.mjs --read-ledger /absolute/psql /absolute/owned-QA-receipt.json");
assert.ok(path.isAbsolute(psqlArg) && path.isAbsolute(outputArg));
const psql = realpathSync(psqlArg);
assert.ok(lstatSync(psql).isFile() && (lstatSync(psql).mode & 0o111), "explicit psql must be executable");
const allowed = ["/private/tmp/zeron-private-rollout-01a13466/", "/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/private-rollout-01a13466/"];
assert.ok(allowed.some(prefix => outputArg.startsWith(prefix)) && outputArg.endsWith(".json"), "ledger receipt must remain in the owned QA artifact directory");
const parent = lstatSync(path.dirname(outputArg));
assert.ok(parent.isDirectory() && !parent.isSymbolicLink() && parent.uid === process.getuid());
assert.ok(!existsSync(outputArg), "refuse replacing an existing ledger receipt");
let value;
for (const relative of [".env", "web/company-console/.env.local", ".env.br-bv.local"]) {
  const file = path.join("/Users/cno/hyper-stigmergic-morphogenesisII", relative);
  if (!existsSync(file)) continue;
  const stat = lstatSync(file);
  assert.ok(stat.isFile() && !stat.isSymbolicLink() && stat.uid === process.getuid() && [0o400, 0o600].includes(stat.mode & 0o777), "source env file must be private and owned");
  for (const line of readFileSync(file, "utf8").split("\n")) {
    const match = line.match(/^\s*(?:export\s+)?HSM_COMPANY_OS_DATABASE_URL=(.*)$/);
    if (!match) continue;
    let raw = match[1].trim();
    if (raw.startsWith("'")) { assert.ok(/^'[^']*'\s*(?:#.*)?$/.test(raw)); raw = raw.slice(1, raw.lastIndexOf("'")); }
    else if (raw.startsWith('"')) { assert.ok(/^"[^"`\\$]*"\s*(?:#.*)?$/.test(raw)); raw = raw.slice(1, raw.lastIndexOf('"')); }
    else { raw = raw.replace(/\s+#.*$/, ""); assert.ok(!/[\s`\\;'"<>|&$]/.test(raw)); }
    value = raw;
  }
}
assert.ok(value, "reviewed runtime connection is not configured");
const url = new URL(value);
assert.ok(["postgres:", "postgresql:"].includes(url.protocol));
assert.equal(url.hostname, "127.0.0.1");
assert.equal(url.port || "5432", "5432");
assert.equal(decodeURIComponent(url.pathname.slice(1)), "hsm_company_os");
assert.equal(decodeURIComponent(url.username), "company_runtime_login");
assert.equal(url.search, "", "unexpected runtime connection options require review");
const env = {
  PATH: "/usr/bin:/bin", HOME: "/Users/cno", LANG: "C", PGHOST: url.hostname,
  PGPORT: url.port || "5432", PGDATABASE: decodeURIComponent(url.pathname.slice(1)),
  PGUSER: decodeURIComponent(url.username), PGPASSWORD: decodeURIComponent(url.password),
  PGCONNECT_TIMEOUT: "5", PGOPTIONS: "-c default_transaction_read_only=on", PGAPPNAME: "zeron-readonly-cutover-inspection",
};
const sql = `BEGIN READ ONLY;
SET LOCAL ROLE hsm_company_runtime;
SELECT json_build_object(
 'schema','zeron.operating_migration_ledger.v1',
 'database',current_database(),'login',session_user,'effectiveRole',current_user,
 'serverAddress',inet_server_addr()::text,'serverPort',inet_server_port(),
 'transactionReadOnly',current_setting('transaction_read_only'),
 'rows',(SELECT json_agg(row_to_json(m)) FROM
  (SELECT version::text AS version,description,success,encode(checksum,'hex') AS checksum
   FROM public._sqlx_migrations ORDER BY version) m))::text;
ROLLBACK;`;
let result;
try { result = execFileSync(psql, ["-XqAt", "--set=ON_ERROR_STOP=1"], { env, input: sql, encoding: "utf8", timeout: 10_000, maxBuffer: 1024 * 1024 }); }
catch (error) { console.error(`Read-only ledger query failed (exit ${error.status ?? "unknown"}); no owner fallback or migration attempted.`); process.exit(1); }
const receipt = JSON.parse(result.trim());
assert.equal(receipt.transactionReadOnly, "on");
assert.equal(receipt.login, "company_runtime_login");
assert.equal(receipt.effectiveRole, "hsm_company_runtime");
assert.ok(Array.isArray(receipt.rows));
receipt.observedAt = new Date().toISOString();
receipt.query = "BEGIN READ ONLY; SET LOCAL ROLE hsm_company_runtime; selected public._sqlx_migrations; ROLLBACK";
writeFileSync(outputArg, JSON.stringify(receipt, null, 2) + "\n", { mode: 0o600, flag: "wx" });
console.log(JSON.stringify({ receipt: outputArg, login: receipt.login, role: receipt.effectiveRole, readOnly: true, rows: receipt.rows.length, operatingDatabaseMutated: false }));
