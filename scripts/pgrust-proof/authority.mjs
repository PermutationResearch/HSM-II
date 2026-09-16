import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { root } from './io.mjs';
import { barrier, equal } from './primitives.mjs';

export async function authorityProofs({ io, service, db, dir, check, blocked }) {
  const seeded = await check(service, 'canonical_authority_fixture', () => {
    const fixture = readFileSync(join(root, 'tests/fixtures/company_os_ledger_roles_adversarial.sql'), 'utf8');
    writeFileSync(join(dir, 'company_os_ledger_roles_adversarial.sql'), fixture);
    return io.sql(service, db, fixture);
  });
  if (seeded.status !== 'passed') {
    blocked(service, 'tenant_isolation_and_permissions', 'Canonical authority fixture failed.');
  } else {
    await check(service, 'tenant_isolation_and_permissions', () => {
      const companyA = '91000000-0000-0000-0000-000000000001';
      const companyB = '91000000-0000-0000-0000-000000000002';
      const read = text => io.sql(service, db, `BEGIN; SET ROLE hsm_company_readonly; ${text} COMMIT;`, 'company_readonly_login');
      // Positive visibility proves that zero-row negative checks aren't vacuous.
      const positive = read(`SELECT company_set_tenant_context('${companyA}'); SELECT count(*) FROM company_terminal_receipts WHERE company_id='${companyA}';`);
      if (!/\n?[1-9][0-9]*$/.test(positive)) throw new Error(`No positive receipt visibility: ${positive}`);
      equal(read(`SELECT company_set_tenant_context('${companyB}'); SELECT count(*) FROM company_terminal_receipts WHERE company_id='${companyA}';`).trim(), '0', 'foreign tenant hidden');
      equal(read(`SET LOCAL app.current_company_id='${companyA}'; SELECT count(*) FROM company_terminal_receipts;`), '0', 'forged GUC denied');
      equal(read('SELECT count(*) FROM company_terminal_receipts;'), '0', 'transaction context expires');
      for (const [login, query] of [
        ['company_runtime_login', 'SET ROLE hsm_company_migration_owner;'],
        ['company_readonly_login', "SET ROLE hsm_company_readonly; UPDATE tasks SET title='forged';"],
        ['company_runtime_login', 'SET ROLE hsm_company_runtime; ALTER TABLE tasks DISABLE TRIGGER ALL;'],
      ]) {
        const denied = io.attempt(service, db, query, login);
        if (denied.status === 0 || !denied.stderr.includes('42501')) throw new Error(`Expected 42501 for ${login}: ${JSON.stringify(denied)}`);
      }
      return { positive_visibility: positive, foreign_tenant_hidden: true, forged_context_denied: true,
        transaction_context_expired: true, role_escalation_and_raw_mutation_denied: true,
        limitation: 'Database lane context checks; HTTP principal authorization is not exercised.' };
    });
    await check(service, 'company_concurrent_run_authority', async () => {
      const company = io.sql(service, db, "INSERT INTO companies(slug,display_name) VALUES('pgrust-run-race','pgrust-run-race') RETURNING id;");
      const task = io.sql(service, db, `INSERT INTO tasks(company_id,title,display_number) VALUES('${company}','Concurrent authority proof',1) RETURNING id;`);
      const first = io.startSql(service, db, `SET application_name='proof_authority_first'; BEGIN;
        INSERT INTO agent_runs(company_id,task_id,external_system,status) VALUES('${company}','${task}','hsm','running');
        SELECT pg_sleep(3); COMMIT;`);
      let second;
      try {
        await barrier(io, service, db, 'proof_authority_first');
        second = io.startSql(service, db, `INSERT INTO agent_runs(company_id,task_id,external_system,status)
          VALUES('${company}','${task}','external_adapter','running');`);
      } finally {
        const outcomes = await Promise.all([first.promise, ...(second ? [second.promise] : [])]);
        io.checked(outcomes[0]);
        if (outcomes.length !== 2 || outcomes[1].status === 0 || !outcomes[1].stderr.includes('23505')) {
          throw new Error(`Expected one authority winner and one 23505 refusal: ${JSON.stringify(outcomes)}`);
        }
      }
      equal(io.sql(service, db, `SELECT count(*) FROM agent_runs WHERE company_id='${company}' AND task_id='${task}' AND status='running'
        AND external_system IN ('hsm','hsm_auto','external_adapter') AND COALESCE(meta->>'task_lifecycle_authority','canonical') <> 'none';`), '1', 'one canonical running agent');
      return { canonical_running_rows: 1, competing_insert_sqlstate: '23505', seam: 'agent_runs public view and canonical authority trigger' };
    });
    await check(service, 'company_outbox_settlement_replay', () => {
      const company = '91000000-0000-0000-0000-000000000002';
      const operation = '94000000-0000-0000-0000-000000000001';
      const prefix = `BEGIN; SET ROLE hsm_company_executor; SELECT company_set_tenant_context('${company}');`;
      const execute = query => io.sql(service, db, `${prefix} ${query} COMMIT;`, 'company_executor_login');
      const begin = `SELECT created FROM company_executor_begin_outbox('${company}','${operation}','pgrust-attempt','pgrust-proof-executor','v1');`;
      equal(execute(begin).trim(), 't', 'first begin');
      equal(execute(begin).trim(), 'f', 'begin replay');
      const settle = `SELECT status,recorded FROM company_executor_settle_outbox('${company}','${operation}','applied','in_progress',0,repeat('b',64),NULL::text);`;
      equal(execute(settle).trim(), 'applied|t', 'first settlement');
      equal(execute(settle).trim(), 'applied|f', 'settlement replay');
      const divergent = io.attempt(service, db, `${prefix} ${settle.replace("repeat('b',64)", "repeat('c',64)")} COMMIT;`, 'company_executor_login');
      if (divergent.status === 0 || !divergent.stderr.includes('23514')) throw new Error(`Changed evidence replay was not refused with 23514: ${JSON.stringify(divergent)}`);
      equal(io.sql(service, db, `SELECT
        (SELECT count(*) FROM company_bead_outbox_attempts WHERE operation_id='${operation}'),
        (SELECT count(*) FROM company_bead_outbox_attempt_results r JOIN company_bead_outbox_attempts a ON a.id=r.attempt_id WHERE a.operation_id='${operation}'),
        (SELECT count(*) FROM company_bead_outbox_events WHERE operation_id='${operation}' AND kind='applied');`), '1|1|1', 'unique attempts/results/applied events');
      return { attempts: 1, results: 1, applied_events: 1, divergent_retry_sqlstate: '23514',
        limitation: 'Claim outbox settlement; task terminal completion has additional generation/run/evidence requirements.' };
    });
  }
  blocked(service, 'company_claim_budget_settlement', 'Full Rust claim-admission, budget-cap, and task-terminal-generation race suites remain required; SQL authority and outbox replay checks are narrower evidence.');
  blocked(service, 'full_schema_backup_restore', 'Full-schema and canonical role graph restore remains required; separate-cluster fixture restore is separately reported.');
}
