import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');

test('multi-tenant stress proof is bounded and checks tenant isolation', () => {
  const source = read('scripts/company-os-multitenant-stress.sh');
  assert.match(source, /HSM_STRESS_TENANTS/);
  assert.match(source, /HSM_STRESS_CONCURRENCY/);
  assert.match(source, /company_id/);
  assert.match(source, /x-hsm-principal-token/i);
  assert.match(source, /cross-tenant|tenant isolation/i);
  assert.match(source, /TENANTS < 2/);
  assert.match(source, /::uuid/);
  assert.match(source, /cleanup failed/i);
  assert.match(source, /ungranted_locks/);
  assert.match(source, /HSM_STRESS_EVIDENCE_DIR/);
  assert.doesNotMatch(source, /wait -n/);
});

test('backup restore proof exercises both scripts and verifies restored data', () => {
  const source = read('scripts/company-os-backup-restore-test.sh');
  assert.match(source, /company_os_backup\.sh/);
  assert.match(source, /company_os_restore\.sh/);
  assert.match(source, /pg_isready|SELECT/);
  assert.match(source, /trap/);
  assert.match(source, /DISPOSABLE_CLUSTERS/);
  assert.match(source, /system_identifier/);
});

test('backup and restore scope canonical roles and propagate restore failures', () => {
  const backup = read('scripts/company_os_backup.sh');
  const restore = read('scripts/company_os_restore.sh');
  for (const role of ['migration_owner', 'runtime', 'executor', 'reconciler', 'readonly']) {
    assert.match(backup, new RegExp(`hsm_company_${role}`));
    assert.match(restore, new RegExp(`hsm_company_${role}`));
  }
  for (const role of ['hsm_admin', 'hsm_vcs_ledger_owner', 'hsm_vcs_ledger_client',
    'hsm_vcs_broker', 'hsm_vcs_broker_login', 'hsm_review_ledger_owner']) {
    assert.match(backup, new RegExp(role));
    assert.match(restore, new RegExp(role));
  }
  assert.match(backup, /rolinherit/);
  assert.match(backup, /rolconnlimit/);
  assert.match(backup, /inherit_option/);
  assert.match(backup, /set_option/);
  assert.match(restore, /conflicting preexisting roles/i);
  assert.match(restore, /pg_extension/);
  assert.doesNotMatch(backup, /pg_dumpall\s+--roles-only/);
  assert.doesNotMatch(restore, /grep[^\n]+\|\|\s*true/);
  assert.match(restore, /refusing nonempty target/i);
});

test('backup restore drill covers role options, memberships, and representative objects', () => {
  const source = read('scripts/company-os-backup-restore-test.sh');
  assert.match(source, /hsm_vcs_broker_login/);
  assert.match(source, /CONNECTION LIMIT 4/);
  assert.match(source, /inherit_option/);
  assert.match(source, /set_option/);
  assert.match(source, /backup_restore_receipts/);
  assert.match(source, /backup_restore_vcs_probe/);
  assert.match(source, /cleanup failed/i);
});

test('PITR plan states recovery objectives, WAL controls, and a drill', () => {
  const source = read('docs/company-os/POSTGRES_PITR_PLAN.md');
  for (const required of ['RPO', 'RTO', 'archive_mode', 'restore_command', 'recovery_target_time', 'drill']) {
    assert.match(source, new RegExp(required, 'i'));
  }
  assert.match(source, /recovery\.signal/);
  assert.match(source, /recovery_target_action.*promote/i);
  assert.match(source, /archive_timeout\s*=\s*(300|5\s*min)/i);
  assert.doesNotMatch(source, /pg_wal_replay_resume/);
});

test('pool model is formula-based and includes reserved headroom', () => {
  const source = read('docs/company-os/POSTGRES_POOL_CAPACITY_MODEL.md');
  for (const required of ['max_connections', 'headroom', 'replica', 'workers', 'pool']) {
    assert.match(source, new RegExp(required, 'i'));
  }
  assert.match(source, /min\s*\(/i);
  const gate = read('scripts/company-os-pool-capacity-check.sh');
  assert.match(gate, /configured_total/);
  assert.match(gate, /exceeds|max_connections/i);
});

test('pool capacity gate fails closed at minima and accepts exact capacity boundary', () => {
  const run = (env) => spawnSync('bash', ['scripts/company-os-pool-capacity-check.sh'], {
    cwd: new URL('..', import.meta.url),
    env: { ...process.env, ...env },
    encoding: 'utf8',
  });
  const common = {
    HSM_PG_MAX_CONNECTIONS: '100',
    HSM_PG_RESERVED_CONNECTIONS: '10',
    HSM_PG_HEADROOM_CONNECTIONS: '20',
    HSM_PG_FIXED_CONNECTIONS: '10',
    HSM_API_REPLICAS: '1',
    HSM_API_POOL_SIZE: '40',
    HSM_WORKER_REPLICAS: '1',
    HSM_WORKER_POOL_SIZE: '20',
  };
  const boundary = run(common);
  assert.equal(boundary.status, 0, boundary.stderr);
  assert.match(boundary.stdout, /remaining=0/);

  for (const [name, value] of [
    ['HSM_PG_RESERVED_CONNECTIONS', '9'],
    ['HSM_PG_HEADROOM_CONNECTIONS', '19'],
    ['HSM_PG_FIXED_CONNECTIONS', '0'],
    ['HSM_API_REPLICAS', '0'],
    ['HSM_API_POOL_SIZE', '0'],
    ['HSM_WORKER_REPLICAS', '0'],
    ['HSM_WORKER_POOL_SIZE', '0'],
  ]) {
    const result = run({ ...common, [name]: value });
    assert.notEqual(result.status, 0, `${name}=${value} unexpectedly passed`);
  }

  const over = run({ ...common, HSM_API_POOL_SIZE: '41' });
  assert.notEqual(over.status, 0, 'one connection over the boundary unexpectedly passed');
});

test('production proof contracts and capacity admission are wired into Company OS CI', () => {
  const workflow = read('.github/workflows/company-os.yml');
  assert.match(workflow, /company-os-production-proofs\.test\.mjs/);
  assert.match(workflow, /company-os-pool-capacity-check\.sh/);
});
