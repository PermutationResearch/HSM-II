#!/usr/bin/env node
import { createHash, randomUUID } from 'node:crypto';
import { mkdirSync, readFileSync, readdirSync, statfsSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { makeIO, root } from './pgrust-proof/io.mjs';
import { primitiveProofs } from './pgrust-proof/primitives.mjs';
import { authorityProofs } from './pgrust-proof/authority.mjs';

const args = process.argv.slice(2);
const operation = args.shift();
if (!['up', 'run', 'status', 'stop'].includes(operation) || args.length !== 2 ||
    args[0] !== '--context' || !/^[a-zA-Z0-9_.-]+$/.test(args[1])) {
  console.error('Usage: node scripts/company-os-pgrust-proof.mjs <up|run|status|stop> --context NAME');
  process.exit(2);
}
const io = makeIO(args[1]);
if (operation === 'up' || operation === 'run') {
  const filesystem = statfsSync(root);
  const available = filesystem.bavail * filesystem.bsize;
  const required = 2 * 1024 ** 3;
  if (available < required) {
    const refusal = { status: 'blocked', decision: 'not_qualified',
      recorded_at: new Date().toISOString(), reason: 'insufficient_host_disk_space',
      available_bytes: available, required_bytes: required,
      checks: ['full_schema_and_extensions', 'tenant_isolation_and_permissions',
        'concurrent_claim_budget_settlement', 'crash_recovery_and_restore'].map(name => ({ name, status: 'blocked' })) };
    console.error(JSON.stringify(refusal, null, 2));
    try {
      const output = join(root, 'runs/pgrust-proof');
      mkdirSync(output, { recursive: true });
      writeFileSync(join(output, `preflight-${Date.now()}.json`), `${JSON.stringify(refusal, null, 2)}\n`);
    } catch { /* Preserve an intelligible refusal even when the disk is completely full. */ }
    process.exit(78);
  }
}
if (operation !== 'run') {
  const commands = { up: ['up', '-d', '--wait', '--wait-timeout', '180', 'postgres', 'pgrust'],
    status: ['ps', '-a'], stop: ['--profile', 'restore', 'stop'] };
  const result = io.command(commands[operation], undefined, 600000);
  process.stdout.write(result.stdout);
  process.stderr.write(result.stderr);
  process.exit(result.status === 0 ? 0 : 1);
}

const id = `proof_${randomUUID().replaceAll('-', '')}`;
const dir = join(root, 'runs/pgrust-proof', id);
mkdirSync(join(dir, 'migrations'), { recursive: true });
const hash = data => createHash('sha256').update(data).digest('hex');
const migrations = readdirSync(join(root, 'migrations')).filter(name => name.endsWith('.sql')).sort()
  .map(name => {
    const sql = readFileSync(join(root, 'migrations', name), 'utf8');
    writeFileSync(join(dir, 'migrations', name), sql);
    return { name, sql, sha256: hash(sql) };
  });
const bootstrap = readFileSync(join(root, 'infrastructure/docker/postgres-init/10-company-os-roles.sh'), 'utf8');
writeFileSync(join(dir, 'bootstrap.sh'), bootstrap);
const report = { schema_version: 1, id, started_at: new Date().toISOString(), context: args[1],
  decision: 'not_qualified', scope: 'Disposable engine compatibility proof; no production connections.',
  migration_count: migrations.length, migration_manifest: migrations.map(({ name, sha256 }) => ({ name, sha256 })),
  bootstrap_sha256: hash(bootstrap), engines: {}, checks: [],
  limitations: ['SQL files applied transactionally through psql; SQLx startup/provenance is not exercised.',
    'SIGKILL exercises process-crash recovery, not host power loss, disk loss, replication, or PITR.',
    'Primitive tests do not establish Company OS correctness when full schema tests are blocked.'] };
function save() { writeFileSync(join(dir, 'report.json'), `${JSON.stringify(report, null, 2)}\n`); }
async function check(engine, name, work, scope = 'company_schema') {
  const entry = { engine, name, scope, status: 'running' };
  report.checks.push(entry); save();
  try {
    entry.evidence = await work(); entry.status = 'passed';
  } catch (error) {
    entry.status = 'failed'; entry.error = error.message;
    if (error.result) entry.process = error.result;
  }
  console.log(`${engine} ${name}: ${entry.status}${entry.error ? ` — ${entry.error.slice(0, 180)}` : ''}`);
  save(); return entry;
}
function blocked(engine, name, reason) {
  report.checks.push({ engine, name, scope: 'company_schema', status: 'blocked', reason }); save();
}

try {
  for (const service of ['postgres', 'pgrust']) {
    const version = io.sql(service, 'proof_admin', 'SELECT version();');
    if (service === 'pgrust' ? !/^pgrust 0\.2\b/.test(version) : !/^PostgreSQL 16\./.test(version)) {
      throw new Error(`Unexpected ${service} identity: ${version}`);
    }
    report.engines[service] = { version, database: id,
      settings: io.sql(service, 'proof_admin', "SELECT name,setting FROM pg_settings WHERE name IN ('fsync','synchronous_commit','full_page_writes') ORDER BY name;") };
    io.sql(service, 'proof_admin', `CREATE DATABASE ${id};`);
    const boot = await check(service, 'canonical_role_bootstrap', () => {
      const env = ['POSTGRES_USER=pilot', `POSTGRES_DB=${id}`, 'COMPANY_OS_SUPERUSER_URL='];
      for (const lane of ['MIGRATION', 'RUNTIME', 'EXECUTOR', 'RECONCILER', 'READONLY', 'VCS_BROKER']) {
        env.push(`COMPANY_OS_${lane}_PASSWORD=proof-${lane.toLowerCase()}-only`);
      }
      const result = io.command(['exec', '-T', ...env.flatMap(value => ['-e', value]), service, 'bash', '-s'], bootstrap);
      writeFileSync(join(dir, `${service}-bootstrap.log`), result.stdout + result.stderr);
      io.checked(result);
      io.sql(service, 'proof_admin', `ALTER DATABASE ${id} OWNER TO hsm_company_migration_owner;`);
      return { log: `${service}-bootstrap.log` };
    });
    let schemaPassed = false;
    if (boot.status === 'passed') {
      const migration = await check(service, 'full_migration_chain', () => {
        let applied = 0;
        for (const item of migrations) {
          const result = io.attempt(service, id, `BEGIN; SET ROLE hsm_company_migration_owner;\n${item.sql}\nCOMMIT;`, 'company_migration_login');
          if (result.status !== 0 || result.error) {
            writeFileSync(join(dir, `${service}-migration-error.log`), result.stdout + result.stderr);
            const error = new Error(`${item.name}: ${result.error ?? result.stderr.trim()}`);
            error.result = { ...result, applied, failed_migration: item.name, sha256: item.sha256 };
            throw error;
          }
          applied++;
          if (applied % 50 === 0) console.log(`${service}: ${applied}/${migrations.length} migrations applied`);
        }
        return { applied, total: migrations.length, snapshot: 'migrations/' };
      });
      schemaPassed = migration.status === 'passed';
    } else blocked(service, 'full_migration_chain', 'Canonical role/extension bootstrap failed.');
    if (schemaPassed) await authorityProofs({ io, service, db: id, dir, check, blocked });
    else for (const name of ['tenant_isolation_and_permissions', 'company_claim_budget_settlement', 'full_schema_backup_restore']) {
      blocked(service, name, 'Full Company OS migration chain did not pass.');
    }
    await primitiveProofs({ io, service, id, dir, check, bootstrap });
  }
} catch (error) {
  report.fatal_error = error.message;
  console.error(error.message);
} finally {
  report.finished_at = new Date().toISOString(); save();
  console.log(`Evidence: ${join(dir, 'report.json')}`);
  // No bounded probe auto-promotes a database to production authority.
  process.exitCode = report.fatal_error || report.checks.some(item => item.status !== 'passed') ? 1 : 0;
}
