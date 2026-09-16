import { createHash } from 'node:crypto';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';

export const equal = (actual, expected, label) => {
  if (actual !== expected) throw new Error(`${label}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
};
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

export async function barrier(io, service, db, name, event = 'PgSleep') {
  for (let attempt = 0; attempt < 100; attempt++) {
    if (io.sql(service, db, `SELECT count(*) FROM pg_stat_activity WHERE application_name='${name}' AND wait_event='${event}';`) === '1') return;
    await sleep(50);
  }
  throw new Error(`Did not observe ${name} at ${event} barrier`);
}

export async function race(io, service, db, firstSql, secondSql, name, skipLocked = false) {
  const first = io.startSql(service, db, `SET application_name='${name}'; ${firstSql}`);
  let second;
  try {
    await barrier(io, service, db, name);
    second = io.startSql(service, db, `SET application_name='${name}_second'; ${secondSql}`);
    if (skipLocked) {
      io.checked(await second.promise);
      equal(io.sql(service, db, `SELECT count(*) FROM pg_stat_activity WHERE application_name='${name}' AND wait_event='PgSleep';`),
        '1', 'second claim completes while first still holds its row lock');
    } else {
      let observed = false;
      for (let attempt = 0; attempt < 40; attempt++) {
        if (io.sql(service, db, `SELECT count(*) FROM pg_stat_activity WHERE application_name='${name}_second' AND wait_event_type='Lock';`) === '1') {
          observed = true; break;
        }
        await sleep(25);
      }
      if (!observed) throw new Error('Second transaction was not observed waiting on the first lock; concurrency not proven');
    }
  } finally {
    const results = await Promise.all([first.promise, ...(second ? [second.promise] : [])]);
    for (const result of results) io.checked(result);
  }
}

export async function primitiveProofs({ io, service, id, dir, check }) {
  const db = `${id}_primitive`;
  const reader = `${id}_reader`;
  io.sql(service, 'proof_admin', `CREATE DATABASE ${db};`);
  await check(service, 'vector_extension_and_indexes', () => {
    io.sql(service, db, `CREATE EXTENSION vector;
      CREATE TABLE memory_probe(id int PRIMARY KEY, embedding vector(3));
      INSERT INTO memory_probe VALUES (1,'[1,0,0]'),(2,'[0,1,0]'),(3,'[0,0,1]');
      CREATE INDEX memory_probe_ivf ON memory_probe USING ivfflat(embedding vector_cosine_ops) WITH(lists=1);
      CREATE INDEX memory_probe_hnsw ON memory_probe USING hnsw(embedding vector_cosine_ops);`);
    equal(io.sql(service, db, "SELECT id FROM memory_probe ORDER BY embedding <=> '[1,0,0]'::vector LIMIT 1;"), '1', 'vector nearest neighbor');
    return { extensions: io.sql(service, db, "SELECT extname,extversion FROM pg_extension WHERE extname='vector';"),
      indexes: ['ivfflat', 'hnsw'], limitation: 'Index creation and nearest-neighbor output; not exhaustive ANN recall.' };
  }, 'required_extension');
  await check(service, 'pgcrypto_digest', () => {
    io.sql(service, db, 'CREATE EXTENSION pgcrypto;');
    equal(io.sql(service, db, "SELECT encode(digest('company-os-proof','sha256'),'hex');"),
      createHash('sha256').update('company-os-proof').digest('hex'), 'SHA-256');
    return io.sql(service, db, "SELECT extname,extversion FROM pg_extension WHERE extname='pgcrypto';");
  }, 'required_extension');

  io.sql(service, db, `CREATE TABLE tenant_probe(id int PRIMARY KEY, company_id int NOT NULL, payload text);
    INSERT INTO tenant_probe VALUES(1,1,'company-a'),(2,2,'company-b');
    CREATE ROLE ${reader} LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS;
    GRANT SELECT ON tenant_probe TO ${reader};
    ALTER TABLE tenant_probe ENABLE ROW LEVEL SECURITY;
    ALTER TABLE tenant_probe FORCE ROW LEVEL SECURITY;
    CREATE POLICY tenant_scope ON tenant_probe FOR SELECT TO ${reader}
      USING(company_id = NULLIF(current_setting('proof.company_id',true),'')::int);
    CREATE TABLE claim_probe(id int PRIMARY KEY, claimed_by text);
    INSERT INTO claim_probe(id) VALUES(1),(2);
    CREATE TABLE budget_probe(id int PRIMARY KEY, spent int NOT NULL CHECK(spent <= 10));
    INSERT INTO budget_probe VALUES(1,0);
    CREATE TABLE settlement_probe(id int PRIMARY KEY, status text NOT NULL);
    INSERT INTO settlement_probe VALUES(1,'open');
    CREATE TABLE receipt_probe(task_id int PRIMARY KEY REFERENCES settlement_probe(id), payload text);
    CREATE TABLE durability_probe(id int PRIMARY KEY, payload text NOT NULL);
    GRANT SELECT ON durability_probe TO ${reader};`);
  await check(service, 'rls_and_readonly_primitives', () => {
    equal(io.sql(service, db, 'SELECT count(*) FROM tenant_probe;', reader), '0', 'missing context');
    equal(io.sql(service, db, "BEGIN; SET LOCAL proof.company_id='1'; SELECT payload FROM tenant_probe; COMMIT;", reader), 'company-a', 'tenant filter');
    const denied = io.attempt(service, db, "UPDATE tenant_probe SET payload='forged';", reader);
    if (denied.status === 0 || !denied.stderr.includes('42501')) throw new Error(`Read-only denial must be SQLSTATE 42501: ${JSON.stringify(denied)}`);
    return { missing_context_hidden: true, selected_tenant_only: true, write_denied_sqlstate: '42501',
      limitation: 'Generic RLS mechanics; Company OS signed context is a separate full-schema check.' };
  }, 'primitive');
  await check(service, 'concurrent_skip_locked_claims', async () => {
    const claim = owner => `BEGIN;
      UPDATE claim_probe SET claimed_by='${owner}' WHERE id IN
        (SELECT id FROM claim_probe WHERE claimed_by IS NULL ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED) RETURNING id;`;
    await race(io, service, db, `${claim('first')} SELECT pg_sleep(3); COMMIT;`, `${claim('second')} COMMIT;`, 'proof_claim_first', true);
    const result = io.sql(service, db, 'SELECT id,claimed_by FROM claim_probe ORDER BY id;');
    equal(result, '1|first\n2|second', 'disjoint claims');
    return result;
  }, 'primitive');
  await check(service, 'concurrent_budget_admission', async () => {
    const spend = `BEGIN; SELECT pg_advisory_xact_lock(hashtext('hsm.company-budget.v1'),hashtext('synthetic-proof-company'));
      UPDATE budget_probe SET spent=spent+7 WHERE id=1 AND spent+7<=10 RETURNING spent;`;
    await race(io, service, db, `${spend} SELECT pg_sleep(3); COMMIT;`, `${spend} COMMIT;`, 'proof_budget_first');
    equal(io.sql(service, db, 'SELECT spent FROM budget_probe WHERE id=1;'), '7', 'only one spend admitted');
    return { contenders: 2, requested_each: 7, budget: 10, committed_spend: 7 };
  }, 'primitive');
  await check(service, 'concurrent_atomic_settlement', async () => {
    const settle = `BEGIN; SELECT id FROM settlement_probe WHERE id=1 FOR UPDATE;
      INSERT INTO receipt_probe VALUES(1,'committed-once') ON CONFLICT DO NOTHING;
      UPDATE settlement_probe SET status='done' WHERE id=1;`;
    await race(io, service, db, `${settle} SELECT pg_sleep(3); COMMIT;`, `${settle} COMMIT;`, 'proof_settle_first');
    equal(io.sql(service, db, "SELECT status,(SELECT count(*) FROM receipt_probe) FROM settlement_probe WHERE id=1;"), 'done|1', 'one settled receipt');
    const rollback = io.attempt(service, db, "BEGIN; INSERT INTO settlement_probe VALUES(2,'done'); INSERT INTO receipt_probe VALUES(2,'must-rollback'); SELECT 1/0; COMMIT;");
    if (rollback.status === 0 || !rollback.stderr.includes('22012')) throw new Error('Fault injection did not reach division-by-zero');
    equal(io.sql(service, db, 'SELECT (SELECT count(*) FROM settlement_probe WHERE id=2)+(SELECT count(*) FROM receipt_probe WHERE task_id=2);'), '0', 'atomic rollback');
    return { receipt_count: 1, failed_transaction_left_rows: 0 };
  }, 'primitive');

  await check(service, 'sigkill_committed_and_uncommitted_data', async () => {
    const settings = io.sql(service, db, "SELECT current_setting('fsync'),current_setting('synchronous_commit'),current_setting('full_page_writes');");
    equal(settings, 'on|on|on', 'durability settings');
    io.sql(service, db, "INSERT INTO durability_probe VALUES(1,'acknowledged-before-crash');");
    const writer = io.startSql(service, db, "SET application_name='proof_uncommitted'; BEGIN; INSERT INTO durability_probe VALUES(2,'must-not-survive'); SELECT pg_sleep(30); COMMIT;");
    try {
      await barrier(io, service, db, 'proof_uncommitted');
      io.checked(io.command(['kill', '-s', 'SIGKILL', service]));
    } finally {
      const outcome = await writer.promise;
      writeFileSync(join(dir, `${service}-interrupted-writer.json`), JSON.stringify(outcome, null, 2));
      io.checked(io.command(['up', '-d', '--wait', '--wait-timeout', '120', service]));
    }
    const value = io.sql(service, db, 'SELECT id,payload FROM durability_probe ORDER BY id;');
    equal(value, '1|acknowledged-before-crash', 'post-crash durable state');
    equal(io.sql(service, db, 'SELECT count(*) FROM receipt_probe;'), '1', 'settlement survives crash');
    const logs = io.command(['logs', '--no-color', '--tail', '150', service]);
    writeFileSync(join(dir, `${service}-recovery.log`), logs.stdout + logs.stderr);
    return { settings, durable_rows: value, recovery_log: `${service}-recovery.log`,
      limitation: 'Container process SIGKILL, with VM and storage left running.' };
  }, 'primitive');

  await check(service, 'separate_cluster_dump_restore', () => {
    const target = `${service}-restore`;
    io.checked(io.command(['--profile', 'restore', 'up', '-d', '--wait', '--wait-timeout', '180', target]));
    const sourceId = io.sql(service, 'proof_admin', 'SELECT system_identifier FROM pg_control_system();');
    const targetId = io.sql(target, 'proof_admin', 'SELECT system_identifier FROM pg_control_system();');
    if (!sourceId || sourceId === targetId) throw new Error('Restore requires distinct cluster system identifiers');
    io.sql(target, 'proof_admin', `CREATE ROLE ${reader} LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS; CREATE DATABASE ${db};`);
    const dump = io.command(['exec', '-T', service, 'pg_dump', '-U', 'pilot', '-d', db]);
    io.checked(dump);
    writeFileSync(join(dir, `${service}-primitive-backup.sql`), dump.stdout);
    const restored = io.attempt(target, db, dump.stdout);
    io.checked(restored);
    equal(io.sql(target, db, 'SELECT id,payload FROM durability_probe ORDER BY id;'),
      '1|acknowledged-before-crash', 'restored committed data');
    equal(io.sql(target, db, 'SELECT count(*) FROM receipt_probe;'), '1', 'restored unique receipt');
    equal(io.sql(target, db, 'SELECT count(*) FROM tenant_probe;', reader), '0', 'restored RLS');
    equal(io.sql(target, db, "BEGIN; SET LOCAL proof.company_id='1'; SELECT payload FROM tenant_probe; COMMIT;", reader), 'company-a', 'restored tenant filter');
    const denied = io.attempt(target, db, "UPDATE durability_probe SET payload='forged';", reader);
    if (denied.status === 0 || !denied.stderr.includes('42501')) throw new Error('Restore lost read-only ACL');
    return { source_system_identifier: sourceId, target_system_identifier: targetId,
      dump_sha256: createHash('sha256').update(dump.stdout).digest('hex'),
      data_receipt_rls_acl_preserved: true,
      limitation: 'Fixture role explicitly provisioned on target; canonical role graph and full Company OS restore are separate.' };
  }, 'primitive');
}
