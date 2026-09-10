// Opt-in concurrency regression. Writes only to one uniquely named disposable
// clone of a local test baseline; never terminates sessions on the source.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const source = process.env.HSM_HANDBOOK_RACE_DATABASE_URL;
const psql = process.env.HSM_PSQL_BIN ?? 'psql';
const literal = value => `'${value.replaceAll("'", "''")}'`;
const digest = value => `sha256:${createHash('sha256').update(value).digest('hex')}`;
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const args = database => ['-X', '-q', '-A', '-t', '-v', 'ON_ERROR_STOP=1', '-d', database];

function sql(database, text) {
  const result = spawnSync(psql, args(database), {
    input: text, encoding: 'utf8', timeout: 20_000, maxBuffer: 1024 * 1024,
  });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
}

function session(database, name, text, keepOpen = false) {
  const child = spawn(psql, args(database), {
    env: { ...process.env, PGAPPNAME: name }, stdio: ['pipe', 'pipe', 'pipe'], timeout: 45_000,
  });
  const state = { child, name, stdout: '', stderr: '', ended: false, status: null };
  child.stdout.on('data', data => { state.stdout += data; });
  child.stderr.on('data', data => { state.stderr += data; });
  // Always join even on spawn failure; do not leave rejected promises pending.
  child.on('error', error => { state.error = error; });
  child.stdin.on('error', error => { state.inputError = error; });
  state.done = new Promise(resolve => child.on('close', (status, signal) => {
    state.ended = true;
    state.status = status;
    state.signal = signal;
    resolve(state);
  }));
  if (keepOpen) child.stdin.write(`${text}\n`);
  else child.stdin.end(text);
  return state;
}

async function until(probe, description) {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    const value = probe();
    if (value) return value;
    await delay(40);
  }
  assert.fail(`timed out waiting for ${description}`);
}

function activity(database, name) {
  const rows = JSON.parse(sql(database, `SELECT COALESCE(json_agg(row), '[]'::json)
    FROM (SELECT pid,pg_blocking_pids(pid) blockers FROM pg_stat_activity
      WHERE datname=current_database() AND application_name=${literal(name)}) row;`));
  return rows[0];
}

function proposalFixture(work) {
  const cli = join(root, 'scripts/gestion-velora-knowledge.mjs');
  const snapshot = join(work, 'snapshot.json');
  const receipt = JSON.parse(execFileSync(process.execPath, [cli, 'freeze', '--out', snapshot]));
  const captured = JSON.parse(readFileSync(snapshot, 'utf8'));
  const draft = join(work, 'draft.md');
  const evidence = join(work, 'evidence.md');
  const proposal = join(work, 'proposal.json');
  writeFileSync(draft, `${captured.files[0].text}\nSynthetic race fixture: verify recipients.\n`);
  writeFileSync(evidence, 'Synthetic concurrency regression; not a customer result.\n');
  execFileSync(process.execPath, [cli, 'propose', '--snapshot', snapshot,
    '--digest', receipt.snapshot_digest, '--handbook', draft, '--evidence', evidence,
    '--out', proposal]);
  const raw = readFileSync(proposal, 'utf8');
  return { raw, value: JSON.parse(raw) };
}

test('a handbook approval cannot commit after an already committed authority revocation', {
  skip: !source && 'set HSM_HANDBOOK_RACE_DATABASE_URL to a local empty baseline *_test database',
  timeout: 100_000,
}, async t => {
  const sourceUrl = new URL(source);
  assert.ok(['postgres:', 'postgresql:'].includes(sourceUrl.protocol));
  assert.ok(['localhost', '127.0.0.1', '[::1]'].includes(sourceUrl.hostname));
  assert.equal(sourceUrl.search, '', 'libpq connection overrides are not allowed');
  const sourceName = decodeURIComponent(sourceUrl.pathname.slice(1));
  assert.match(sourceName, /^[a-zA-Z0-9_]+_test$/);
  const cloneName = `hsm_handbook_race_${randomUUID().replaceAll('-', '')}_test`;
  const cloneUrl = new URL(sourceUrl);
  cloneUrl.pathname = `/${cloneName}`;
  const adminUrl = new URL(sourceUrl);
  adminUrl.pathname = '/postgres';
  const db = cloneUrl.toString();
  const admin = adminUrl.toString();
  const work = mkdtempSync(join(tmpdir(), 'hsm-handbook-race-'));
  const sessions = [];
  let cloned = false;
  try {
    assert.equal(sql(source, "SELECT count(*) FROM public.companies;"), '0', 'empty test baseline required');
    assert.equal(sql(source, "SELECT to_regclass('public.company_handbook_proposals') IS NULL;"), 't',
      'baseline must precede migration 20260909010000');
    // A busy template fails. Never terminate another test's source connections.
    sql(admin, `SET statement_timeout='10s'; CREATE DATABASE "${cloneName}" TEMPLATE "${sourceName}";`);
    cloned = true;
    t.diagnostic(`created disposable clone ${cloneName}`);
    const { raw, value } = proposalFixture(work);
    const company = randomUUID(), task = randomUUID(), run = randomUUID();
    const agent = randomUUID(), reviewer = randomUUID();
    const bearer = 'synthetic-handbook-race-proposer-bearer';
    const humanBearer = 'synthetic-handbook-race-human-bearer';
    sql(db, `BEGIN; SET LOCAL statement_timeout='20s'; SET LOCAL standard_conforming_strings=on;
      SET LOCAL ROLE hsm_company_migration_owner;
      ${readFileSync(join(root, 'migrations/20260909010000__handbook_proposal_drafts.sql'), 'utf8')}
      RESET ROLE;
      INSERT INTO companies(id,slug,display_name) VALUES('${company}','handbook-race','Race fixture');
      SELECT company_set_tenant_context('${company}');
      INSERT INTO tasks(id,company_id,title,display_number) VALUES('${task}','${company}','Race fixture',1);
      INSERT INTO agent_runs(id,company_id,task_id,external_system,status)
        VALUES('${run}','${company}','${task}','hsm','success');
      INSERT INTO company_agents(id,company_id,name,role,status)
        VALUES('${agent}','${company}','race-agent','worker','active');
      SELECT format('SET LOCAL ROLE %I',pg_get_userbyid(relowner))
        FROM pg_class WHERE oid='public.company_agents'::regclass
      \\gexec
      INSERT INTO company_agents(id,company_id,name,role,status)
        VALUES('${reviewer}','${company}','race-reviewer','owner','active');
      RESET ROLE;
      INSERT INTO company_principal_tokens(id,company_id,principal,token_hash,created_by,principal_kind,principal_id)
        VALUES('${agent}','${company}','race-agent',encode(sha256(convert_to('${bearer}','UTF8')),'hex'),'test','company_agent','${agent}'),
          ('${reviewer}','${company}','race-reviewer',encode(sha256(convert_to('${humanBearer}','UTF8')),'hex'),'test','company_agent','${reviewer}');
      INSERT INTO user_identities(id,company_id,provider,provider_user_id)
        VALUES('${reviewer}','${company}','test-human','race-reviewer');
      INSERT INTO company_roles(id,company_id,role_key,display_name)
        VALUES('${reviewer}','${company}','owner','Owner');
      INSERT INTO company_role_bindings(id,company_id,role_id,principal_type,principal_ref)
        SELECT '${reviewer}','${company}','${reviewer}','user',internal_user_id::text
          FROM user_identities WHERE id='${reviewer}';
      INSERT INTO company_review_human_authorities(company_id,principal_token_id,company_agent_id,
        principal_name,principal_role,token_hash,user_identity_id,role_binding_id,user_role_key,attested_by)
        VALUES('${company}','${reviewer}','${reviewer}','race-reviewer','owner',
          encode(sha256(convert_to('${humanBearer}','UTF8')),'hex'),'${reviewer}','${reviewer}','owner','test-fixture');
      SET LOCAL ROLE hsm_company_runtime;
      SELECT company_handbook_submit_proposal('${company}','${task}','${run}','${randomUUID()}',
        ${literal(raw)},'${digest(raw)}','${agent}','${bearer}','race-agent');
      COMMIT;`);
    const proposal = sql(db, `BEGIN; SELECT company_set_tenant_context('${company}');
      SELECT id FROM company_handbook_proposals WHERE company_id='${company}'; COMMIT;`);
    assert.match(proposal, /^[0-9a-f-]{36}$/);
    const prefix = `BEGIN; SET LOCAL statement_timeout='30s'; SELECT company_set_tenant_context('${company}');`;
    const lock = session(db, `${cloneName}_a`, `${prefix}
      SELECT id FROM company_handbook_proposals WHERE id='${proposal}' FOR UPDATE;
      SELECT 'PROPOSAL_LOCK_HELD';`, true);
    sessions.push(lock);
    await until(() => {
      assert.ok(!lock.ended, `proposal holder exited before lock acquisition: ${lock.stderr}`);
      return lock.stdout.includes('PROPOSAL_LOCK_HELD');
    }, 'proposal lock acquisition');
    const lockPid = activity(db, lock.name).pid;
    const decision = session(db, `${cloneName}_b`, `${prefix}
      SET LOCAL ROLE hsm_company_runtime;
      SELECT company_handbook_decide_proposal('${company}','${proposal}','${digest(raw)}',
        '${value.base_snapshot.digest}','${value.document.base_digest}','${randomUUID()}',
        'approved','${reviewer}','${humanBearer}','race-reviewer','Reviewed synthetic race evidence.');
      COMMIT; SELECT 'DECISION_COMMITTED';`);
    sessions.push(decision);
    const blockedDecision = await until(() => {
      assert.ok(!decision.ended, `decision exited before contention: ${decision.stderr}`);
      const row = activity(db, decision.name);
      return row?.blockers.includes(lockPid) && row;
    }, 'decision waiting behind the proposal lock');
    t.diagnostic('observed decision blocked by proposal holder using pg_blocking_pids');
    const revoke = session(db, `${cloneName}_r`, `${prefix}
      SET LOCAL ROLE hsm_review_ledger_owner;
      SELECT company_review_revoke_human_authority('${company}','${reviewer}',
        'race-test','Synthetic concurrent revocation','{}'::jsonb);
      COMMIT; SELECT 'REVOCATION_COMMITTED';`);
    sessions.push(revoke);
    const ordering = await until(() => {
      if (revoke.ended) {
        assert.equal(revoke.status, 0, revoke.stderr);
        assert.ok(revoke.stdout.includes('REVOCATION_COMMITTED'));
        return 'revocation_first';
      }
      const row = activity(db, revoke.name);
      return row?.blockers.includes(blockedDecision.pid) && 'decision_fenced_revocation';
    }, 'revocation commit or its authority-lock wait behind decision');
    t.diagnostic(`observed order: ${ordering}`);
    lock.child.stdin.end("COMMIT; SELECT 'PROPOSAL_LOCK_RELEASED';\n");
    await Promise.all([lock.done, decision.done, revoke.done]);
    assert.equal(lock.status, 0, lock.stderr);
    assert.equal(revoke.status, 0, revoke.stderr);
    const count = Number(sql(db, `BEGIN; SELECT company_set_tenant_context('${company}');
      SELECT count(*) FROM company_handbook_decisions WHERE company_id='${company}'; COMMIT;`));
    if (ordering === 'revocation_first') {
      assert.equal(count, 0,
        'approval committed AFTER revocation had already committed while decision waited for proposal lock');
      assert.notEqual(decision.status, 0, 'revoked decision unexpectedly succeeded');
      assert.match(decision.stderr, /live human owner\/admin bearer/);
    } else {
      assert.equal(decision.status, 0, decision.stderr);
      assert.ok(decision.stdout.includes('DECISION_COMMITTED'));
      assert.equal(count, 1, 'authority-fenced decision must linearize before revocation');
    }
  } finally {
    // Terminate only child processes created by this test, and join all of them.
    for (const state of sessions) if (!state.ended) state.child.kill('SIGTERM');
    await Promise.all(sessions.map(state => state.done));
    if (cloned) {
      // No FORCE and no backend termination: a leftover session causes failure.
      sql(admin, `SET statement_timeout='10s'; DROP DATABASE "${cloneName}";`);
      assert.equal(sql(admin, `SELECT count(*) FROM pg_database WHERE datname='${cloneName}';`), '0');
      t.diagnostic(`dropped disposable clone ${cloneName}; source untouched`);
    }
    rmSync(work, { recursive: true, force: true });
  }
});
