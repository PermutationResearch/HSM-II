import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const runner = fileURLToPath(new URL('./company-os-integration-runtime.mjs', import.meta.url));
const password = 'ab'.repeat(24);
const users = {
  HSM_COMPANY_OS_DATABASE_URL: 'company_runtime_login',
  HSM_COMPANY_OS_MIGRATION_DATABASE_URL: 'company_migration_login',
  HSM_COMPANY_OS_EXECUTOR_DATABASE_URL: 'company_executor_login',
  HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL: 'company_reconciler_login',
  HSM_COMPANY_OS_READ_ONLY_DATABASE_URL: 'company_readonly_login',
};
function environment(database = 'integration_fresh') {
  return {
    PATH: process.env.PATH, HSM_COMPANY_OS_IGNORE_ENV_FILES: '1', HSM_COMPANY_OS_AUTO_MIGRATE: '0',
    HSM_INTEGRATION_DATABASE_KIND: 'fresh', HSM_CONSOLE_URL: 'http://127.0.0.1:21000',
    HSM_COMPANY_CONSOLE_URL: 'http://127.0.0.1:31000',
    ...Object.fromEntries(Object.entries(users).map(([key, user]) =>
      [key, `postgresql://${user}:${password}@127.0.0.1:55000/${database}`])),
  };
}
function invoke(env) {
  const result = spawnSync(process.execPath, [runner, '--binary', '/missing/integration-binary',
    '--console-dir', '/missing/production-console'], { env, encoding: 'utf8', timeout: 5000 });
  assert(!result.error, result.error?.message);
  assert.equal(result.status, 1, 'unsafe/missing inputs must refuse before any services start');
  assert(!`${result.stdout}${result.stderr}`.includes(password), 'database credentials must remain redacted');
  return result.stderr;
}

test('refuses a shared database name even on the local host and migration principal', () => {
  assert.match(invoke(environment('operating_company')), /private workflow database URLs are required/);
});
test('refuses a lane pointed at another cluster', () => {
  const env = environment();
  env.HSM_COMPANY_OS_EXECUTOR_DATABASE_URL = env.HSM_COMPANY_OS_EXECUTOR_DATABASE_URL.replace(':55000/', ':55001/');
  assert.match(invoke(env), /database lanes must share the private cluster/);
});
test('refuses an executor credential substituted into the migration lane', () => {
  const env = environment();
  env.HSM_COMPANY_OS_MIGRATION_DATABASE_URL = env.HSM_COMPANY_OS_EXECUTOR_DATABASE_URL;
  assert.match(invoke(env), /private workflow database URLs are required/);
});
test('refuses dotenv loading and automatic migrations before launching anything', () => {
  for (const key of ['HSM_COMPANY_OS_IGNORE_ENV_FILES', 'HSM_COMPANY_OS_AUTO_MIGRATE']) {
    const env = environment(); env[key] = env[key] === '1' ? '0' : '1';
    assert.match(invoke(env), /private workflow flags are required/);
  }
});
test('private database routing alone cannot substitute for a built app', () => {
  assert.match(invoke(environment()), /built binary and production Console are required/);
});

test('legacy profile refuses an absent or false generated-cluster proof', () => {
  for (const proof of [undefined, 'operating']) {
    const env = { ...environment(), HSM_COMPANY_OS_MIGRATION_PROFILE: 'legacy493-v1' };
    if (proof) env.HSM_LEGACY_REHEARSAL_OWNED = proof;
    assert.match(invoke(env), /legacy profile requires the owned generated fixture/);
  }
});
test('legacy profile refuses the canonical fixture socket namespace', () => {
  const env = { ...environment(), HSM_COMPANY_OS_MIGRATION_PROFILE: 'legacy493-v1',
    HSM_LEGACY_REHEARSAL_OWNED: 'generated_cluster', HSM_INTEGRATION_FIXTURE_PG_SOCKET: '/private/tmp/cos-integration-pg-Abc123/socket' };
  assert.match(invoke(env), /legacy profile requires its generated fixture socket/);
});
test('owned legacy fixture routing still requires actual built app inputs', () => {
  const env = { ...environment(), HSM_COMPANY_OS_MIGRATION_PROFILE: 'legacy493-v1',
    HSM_LEGACY_REHEARSAL_OWNED: 'generated_cluster', HSM_INTEGRATION_FIXTURE_PG_SOCKET: '/private/tmp/cos-legacy493-pg-Abc123/socket' };
  assert.match(invoke(env), /built binary and production Console are required/);
});
