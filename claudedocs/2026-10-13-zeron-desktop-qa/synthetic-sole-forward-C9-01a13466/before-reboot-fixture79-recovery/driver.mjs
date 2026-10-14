// All database writes occur on a cluster this process initialized and started.
import { createHash, randomBytes, randomInt } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';

function postgresBin() {
  const candidates = [process.env.HSM_TEST_PG_BIN,
    '/opt/homebrew/opt/postgresql@16/bin', '/usr/local/opt/postgresql@16/bin',
    '/usr/lib/postgresql/16/bin', ...(process.env.PATH ?? '').split(':')].filter(Boolean);
  const dir = candidates.find(path => ['initdb', 'pg_ctl', 'psql', 'createdb'].every(binary => existsSync(join(path, binary))));
  if (!dir) throw new Error('PostgreSQL tools missing: set HSM_TEST_PG_BIN to a PostgreSQL 16+ bin directory (with pgvector for Company OS)');
  return dir;
}

export async function verifyPostgres({ checkout, out, manifest, checks, gate, assertUnchanged }) {
  const pg = postgresBin();
  const work = mkdtempSync('/private/tmp/cos-integration-pg-');
  const data = join(work, 'data');
  const sockets = join(work, 'socket');
  const logs = join(out, `logs-${Date.now()}-${randomBytes(4).toString('hex')}`);
  mkdirSync(logs, { mode: 0o700 });
  mkdirSync(sockets, { mode: 0o700 });
  const port = randomInt(50000, 65000);
  const apiPort = randomInt(20000, 30000);
  const consolePort = randomInt(30000, 40000);
  const passwords = Object.fromEntries(['MIGRATION', 'RUNTIME', 'EXECUTOR', 'RECONCILER', 'READONLY', 'VCS_BROKER']
    .map(lane => [lane, randomBytes(24).toString('hex')]));
  const adminPassword = randomBytes(24).toString('hex');
  const secrets = [...Object.values(passwords), adminPassword];
  const redact = text => secrets.reduce((value, secret) => value.replaceAll(secret, '<redacted>'), text);
  // No ambient database URL, service config, token, or application secret.
  const env = {};
  for (const key of ['PATH', 'HOME', 'USER', 'LOGNAME', 'TMPDIR', 'LANG', 'LC_ALL', 'SYSTEMROOT']) {
    if (process.env[key]) env[key] = process.env[key];
  }
  env.PATH = `${pg}:${env.PATH ?? ''}`;
  env.PGHOST = sockets; env.PGPORT = String(port); env.PGUSER = 'integration_admin';
  env.PGCONNECT_TIMEOUT = '5';
  const url = (login, password, database) => `postgresql://${login}:${password}@127.0.0.1:${port}/${database}`;
  let started = false;
  let sequence = 0;
  function execute(name, argv, options = {}) {
    const log = join(logs, `${String(++sequence).padStart(2, '0')}.log`);
    const result = spawnSync(argv[0], argv.slice(1), {
      cwd: checkout, env, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024,
      timeout: 600000, ...options,
    });
    const output = redact(`${result.stdout ?? ''}${result.stderr ?? ''}${result.error?.message ?? ''}`);
    writeFileSync(log, output, { mode: 0o600 });
    const passed = !result.error && result.status === 0;
    gate({ name, status: passed ? 'passed' : 'failed', log, exit_code: result.status });
    console.error(`integration: ${name}: ${passed ? 'passed' : 'failed'}`);
    if (!passed) throw new Error(`${name} failed${result.signal ? ` (${result.signal})` : ''}: ${output.slice(-5000)}\nLog: ${log}`);
    return result.stdout;
  }
  const psql = (name, database, sql, login = 'integration_admin') => execute(name,
    [join(pg, 'psql'), '-Xq', '-v', 'ON_ERROR_STOP=1', '-U', login, '-d', database], { input: sql });
  function cleanup() {
    if (started || existsSync(join(data, 'postmaster.pid'))) {
      execute('temporary cluster cleanup', [join(pg, 'pg_ctl'), '-D', data, '-m', 'immediate', '-w', 'stop']);
      started = false;
    }
    if (existsSync(join(work, 'postgres.log'))) writeFileSync(join(logs, 'postgres.log'), redact(readFileSync(join(work, 'postgres.log'), 'utf8')), { mode: 0o600 });
    rmSync(work, { recursive: true, force: true });
  }
  const onSignal = () => { try { cleanup(); } finally { process.exit(130); } };
  process.once('SIGINT', onSignal); process.once('SIGTERM', onSignal);
  try {
    const passwordFile = join(work, 'admin-password');
    writeFileSync(passwordFile, adminPassword, { mode: 0o600 });
    execute('initialize temporary cluster', [join(pg, 'initdb'), '-D', data, '-U', 'integration_admin',
      '--no-locale', '--encoding=UTF8', '--auth-local=trust', '--auth-host=scram-sha-256',
      `--pwfile=${passwordFile}`, '-c', 'shared_memory_type=mmap', '-c', 'dynamic_shared_memory_type=posix']);
    execute('start temporary cluster', [join(pg, 'pg_ctl'), '-D', data, '-l', join(work, 'postgres.log'),
      '-o', `-p ${port} -k ${sockets} -c listen_addresses=127.0.0.1 -c shared_memory_type=mmap`, '-w', 'start']);
    started = true;

    const bootstrap = join(checkout, 'infrastructure/docker/postgres-init/10-company-os-roles.sh');
    if (!existsSync(bootstrap)) throw new Error('candidate lacks the Company OS role bootstrap');
    function createDatabase(database) {
      execute(`create ${database}`, [join(pg, 'createdb'), database]);
      const bootstrapEnv = { ...env, COMPANY_OS_SUPERUSER_URL: url('integration_admin', adminPassword, database) };
      for (const [lane, password] of Object.entries(passwords)) bootstrapEnv[`COMPANY_OS_${lane}_PASSWORD`] = password;
      execute(`${database} role bootstrap`, ['bash', bootstrap], { env: bootstrapEnv });
      psql(`${database} ownership`, database, `
        ALTER DATABASE ${database} OWNER TO hsm_company_migration_owner;
        REVOKE CREATE ON SCHEMA public FROM PUBLIC;
        GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner, hsm_vcs_ledger_owner, hsm_review_ledger_owner;
        SET ROLE hsm_company_migration_owner;
        CREATE TABLE _sqlx_migrations (
          version BIGINT PRIMARY KEY, description TEXT NOT NULL,
          installed_on TIMESTAMPTZ NOT NULL DEFAULT now(), success BOOLEAN NOT NULL,
          checksum BYTEA NOT NULL, execution_time BIGINT NOT NULL
        );`);
    }
    function apply(name, database, rows, baseline = false) {
      let sql = 'SET ROLE hsm_company_migration_owner;\n';
      for (const row of rows) {
        const bytes = baseline ? spawnSync('git', ['show', `${manifest.base}:migrations/${row.name}`], {
          cwd: checkout, maxBuffer: 32 * 1024 * 1024,
        }) : { status: 0, stdout: readFileSync(join(checkout, 'migrations', row.name)) };
        if (bytes.status !== 0) throw new Error(`cannot read baseline migration ${row.name}`);
        const text = bytes.stdout.toString('utf8');
        if (createHash('sha384').update(bytes.stdout).digest('hex') !== row.checksum) throw new Error(`migration checksum changed: ${row.name}`);
        if (/^\s*\\/m.test(text)) throw new Error(`psql meta commands are not allowed in migration ${row.name}`);
        const transactional = !text.startsWith('-- no-transaction');
        const description = row.name.replace(/^\d+__/, '').replace(/\.sql$/, '').replaceAll('_', ' ').replaceAll("'", "''");
        sql += `\n${transactional ? 'BEGIN;' : ''}\n${text}\nINSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (${row.version},'${description}',true,decode('${row.checksum}','hex'),0);\n${transactional ? 'COMMIT;' : ''}\n`;
      }
      psql(name, database, sql, 'company_migration_login');
    }
    function laneEnv(database) {
      const result = { ...env, APP_ENV: 'development', HSM_COMPANY_OS_IGNORE_ENV_FILES: '1',
        HSM_COMPANY_OS_AUTO_MIGRATE: '0', HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS: manifest.migrations.map(row => row.version).join(','),
        HSM_INTEGRATION_DATABASE_KIND: database === 'integration_fresh' ? 'fresh' : 'upgrade',
        HSM_CONSOLE_PORT: String(apiPort), HSM_CONSOLE_URL: `http://127.0.0.1:${apiPort}`,
        HSM_COMPANY_CONSOLE_PORT: String(consolePort), HSM_COMPANY_CONSOLE_URL: `http://127.0.0.1:${consolePort}`,
        PGHOST: '127.0.0.1', PGUSER: 'company_runtime_login', PGDATABASE: database, PGPASSWORD: passwords.RUNTIME };
      const lanes = [
        ['HSM_COMPANY_OS_DATABASE_URL', 'company_runtime_login', 'RUNTIME'],
        ['HSM_COMPANY_OS_MIGRATION_DATABASE_URL', 'company_migration_login', 'MIGRATION'],
        ['HSM_COMPANY_OS_EXECUTOR_DATABASE_URL', 'company_executor_login', 'EXECUTOR'],
        ['HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL', 'company_reconciler_login', 'RECONCILER'],
        ['HSM_COMPANY_OS_READ_ONLY_DATABASE_URL', 'company_readonly_login', 'READONLY'],
      ];
      for (const [key, login, lane] of lanes) result[key] = url(login, passwords[lane], database);
      result.DATABASE_URL = result.HSM_COMPANY_OS_DATABASE_URL;
      return result;
    }
    function check(check, database) {
      assertUnchanged();
      execute(`${database} ${check.kind}: ${check.name}`, check.argv, { env: laneEnv(database) });
      assertUnchanged();
    }
    createDatabase('integration_fresh');
    apply('fresh migrations', 'integration_fresh', manifest.migrations);
    for (const entry of checks.filter(row => row.kind === 'build')) check(entry, 'integration_fresh');
    for (const entry of checks.filter(row => row.kind === 'runtime')) check(entry, 'integration_fresh');
    createDatabase('integration_upgrade');
    apply('baseline migrations', 'integration_upgrade', manifest.baseline, true);
    const baselineVersions = new Set(manifest.baseline.map(row => row.version));
    // Owned QA substitution ONLY: all initialization, baseline/fresh migrations,
    // acceptance checks, role bootstrap and cleanup stay byte-identical.
    const preparation = JSON.parse(readFileSync("/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/private-rollout-C9-01a13466/sole-forward-preparation.json", 'utf8'));
    const sourceSql = readFileSync("/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/private-rollout-C9-01a13466/sole-forward-20261013110000.sql", 'utf8');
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
    },null,2)+'\n', {mode:0o600});
    // Use generated SCRAM credentials over TCP so address/port/login checks
    // execute, rather than letting Unix-socket NULL address bypass comparisons.
    execute('guarded sole-forward upgrade application',
      [join(pg,'psql'),'-Xq','-v','ON_ERROR_STOP=1','-U','company_migration_login','-d','integration_upgrade'],
      {input:syntheticSql,env:{...env,PGHOST:'127.0.0.1',PGPASSWORD:passwords.MIGRATION}});
    psql('guarded sole-forward SQLx bookkeeping', 'integration_upgrade',
      "BEGIN READ ONLY; SET LOCAL ROLE hsm_company_migration_owner; DO \$bookkeeping\$ BEGIN " +
      "IF (SELECT count(*) FROM public._sqlx_migrations) <> 494 OR NOT EXISTS (SELECT 1 FROM public._sqlx_migrations WHERE version=20261013110000 AND description=' desktop ui state recovery' AND success AND execution_time >= 0 AND checksum=decode('" + pending[0].checksum + "','hex')) THEN RAISE EXCEPTION 'synthetic sole-forward bookkeeping mismatch'; END IF; END \$bookkeeping\$; ROLLBACK;",
      'company_migration_login');
    for (const entry of checks.filter(row => row.kind === 'runtime')) check(entry, 'integration_upgrade');
  } finally {
    try { cleanup(); } finally {
      process.removeListener('SIGINT', onSignal); process.removeListener('SIGTERM', onSignal);
    }
  }
}
