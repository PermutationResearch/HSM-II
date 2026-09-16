// Opt-in concurrency proof against a uniquely named disposable clone of a
// local empty test baseline. The source database is never mutated.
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
    input: text, encoding: 'utf8', timeout: 30_000, maxBuffer: 1024 * 1024,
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
  writeFileSync(draft, `${captured.files[0].text}\nSynthetic admission race fixture.\n`);
  writeFileSync(evidence, 'Synthetic concurrency evidence; not a customer result.\n');
  execFileSync(process.execPath, [cli, 'propose', '--snapshot', snapshot,
    '--digest', receipt.snapshot_digest, '--handbook', draft, '--evidence', evidence,
    '--out', proposal]);
  const raw = readFileSync(proposal, 'utf8');
  return { raw, value: JSON.parse(raw) };
}

test('handbook publication and fresh admission have one current-revision order', {
  skip: !source && 'set HSM_HANDBOOK_RACE_DATABASE_URL to a local empty baseline *_test database',
  timeout: 100_000,
}, async t => {
  const sourceUrl = new URL(source);
  assert.ok(['postgres:', 'postgresql:'].includes(sourceUrl.protocol));
  assert.ok(['localhost', '127.0.0.1', '[::1]'].includes(sourceUrl.hostname));
  assert.equal(sourceUrl.search, '', 'libpq connection overrides are not allowed');
  const sourceName = decodeURIComponent(sourceUrl.pathname.slice(1));
  assert.match(sourceName, /^[a-zA-Z0-9_]+_test$/);
  const cloneName = `hsm_handbook_admission_${randomUUID().replaceAll('-', '')}_test`;
  const cloneUrl = new URL(sourceUrl);
  cloneUrl.pathname = `/${cloneName}`;
  const adminUrl = new URL(sourceUrl);
  adminUrl.pathname = '/postgres';
  const db = cloneUrl.toString();
  const admin = adminUrl.toString();
  const work = mkdtempSync(join(tmpdir(), 'hsm-handbook-admission-race-'));
  const sessions = [];
  let cloned = false;
  try {
    assert.equal(sql(source, 'SELECT count(*) FROM public.companies;'), '0',
      'empty test baseline required');
    assert.equal(sql(source, "SELECT to_regclass('public.company_handbook_proposals') IS NULL;"), 't',
      'baseline must precede migration 20260909010000');
    sql(admin, `SET statement_timeout='10s'; CREATE DATABASE "${cloneName}" TEMPLATE "${sourceName}";`);
    cloned = true;
    t.diagnostic(`created disposable clone ${cloneName}`);

    const { raw, value } = proposalFixture(work);
    const company = randomUUID(), task = randomUUID(), run = randomUUID();
    const agent = randomUUID(), reviewer = randomUUID();
    const proposalKey = randomUUID(), decisionKey = randomUUID();
    const baselineKey = randomUUID(), successorKey = randomUUID();
    const bearer = 'synthetic-admission-race-agent-bearer';
    const humanBearer = 'synthetic-admission-race-human-bearer';
    sql(db, `BEGIN; SET LOCAL statement_timeout='30s'; SET LOCAL standard_conforming_strings=on;
      SET LOCAL ROLE hsm_company_migration_owner;
      ${readFileSync(join(root, 'migrations/20260909010000__handbook_proposal_drafts.sql'), 'utf8')}
      ${readFileSync(join(root, 'migrations/20260909020000__handbook_revisions_and_vectors.sql'), 'utf8')}
      RESET ROLE;
      INSERT INTO companies(id,slug,display_name) VALUES('${company}','handbook-admission-race','Race fixture');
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
      SELECT company_handbook_submit_proposal('${company}','${task}','${run}','${proposalKey}',
        ${literal(raw)},'${digest(raw)}','${agent}','${bearer}','race-agent');
      SELECT company_handbook_publish_revision('${company}','${task}','${run}',
        (SELECT id FROM company_handbook_proposals WHERE company_id='${company}'),'${digest(raw)}',
        'baseline','${baselineKey}',NULL,NULL,'${reviewer}','${humanBearer}','race-reviewer',
        'Adopt exact synthetic baseline for the admission race.');
      SELECT company_handbook_decide_proposal('${company}',
        (SELECT id FROM company_handbook_proposals WHERE company_id='${company}'),'${digest(raw)}',
        '${value.base_snapshot.digest}','${value.document.base_digest}','${decisionKey}','approved',
        '${reviewer}','${humanBearer}','race-reviewer','Approve exact synthetic successor.');
      COMMIT;`);
    const baseline = sql(db, `BEGIN; SELECT company_set_tenant_context('${company}');
      SELECT id FROM company_handbook_revisions WHERE company_id='${company}'; COMMIT;`);
    const proposal = `(SELECT id FROM company_handbook_proposals WHERE company_id='${company}')`;
    const decision = `(SELECT id FROM company_handbook_decisions WHERE company_id='${company}')`;
    const prefix = `BEGIN; SET LOCAL statement_timeout='30s'; SELECT company_set_tenant_context('${company}');`;
    const publish = `SELECT company_handbook_publish_revision('${company}','${task}','${run}',
      ${proposal},'${digest(raw)}','approved_change','${successorKey}','${baseline}',${decision},
      '${reviewer}','${humanBearer}','race-reviewer','Publish exact approved synthetic successor.')`;
    const sessionPrefix = `hsm_hb_${company.slice(0, 8)}`;

    // If admission obtains the shared lock first, publication cannot commit
    // until the transaction containing admission releases it.
    const admittedFirst = session(db, `${sessionPrefix}_admit_first`, `${prefix}
      SET LOCAL ROLE hsm_company_runtime;
      SELECT (company_handbook_admit_revision('${company}','${baseline}','fresh')).id;
      SELECT 'ADMISSION_LOCK_HELD';`, true);
    sessions.push(admittedFirst);
    await until(() => {
      assert.ok(!admittedFirst.ended, admittedFirst.stderr);
      return admittedFirst.stdout.includes('ADMISSION_LOCK_HELD');
    }, 'fresh admission lock acquisition');
    const admitPid = activity(db, admittedFirst.name).pid;
    const publishSecond = session(db, `${sessionPrefix}_publish_second`, `${prefix}
      SET LOCAL ROLE hsm_company_runtime; ${publish}; ROLLBACK;
      SELECT 'PUBLICATION_ROLLED_BACK';`);
    sessions.push(publishSecond);
    await until(() => {
      assert.ok(!publishSecond.ended, publishSecond.stderr);
      const row = activity(db, publishSecond.name);
      return row?.blockers.includes(admitPid) && row;
    }, 'publication waiting behind fresh admission');
    admittedFirst.child.stdin.end("COMMIT; SELECT 'ADMISSION_COMMITTED';\n");
    await Promise.all([admittedFirst.done, publishSecond.done]);
    assert.equal(admittedFirst.status, 0, admittedFirst.stderr);
    assert.equal(publishSecond.status, 0, publishSecond.stderr);
    assert.ok(publishSecond.stdout.includes('PUBLICATION_ROLLED_BACK'));
    assert.equal(sql(db, `BEGIN; SELECT company_set_tenant_context('${company}');
      SELECT count(*) FROM company_handbook_revisions; COMMIT;`), '1');
    t.diagnostic('observed publication blocked until fresh admission committed');

    // If publication owns the lock first, admission of the old preselected
    // revision waits, observes the committed successor, and refuses stale.
    const publishFirst = session(db, `${sessionPrefix}_publish_first`, `${prefix}
      SELECT pg_advisory_xact_lock(hashtextextended('handbook:${company}',0));
      SELECT 'PUBLICATION_LOCK_HELD';`, true);
    sessions.push(publishFirst);
    await until(() => {
      assert.ok(!publishFirst.ended, publishFirst.stderr);
      return publishFirst.stdout.includes('PUBLICATION_LOCK_HELD');
    }, 'publication lock acquisition');
    const publishPid = activity(db, publishFirst.name).pid;
    const admitSecond = session(db, `${sessionPrefix}_admit_second`, `${prefix}
      SET LOCAL ROLE hsm_company_runtime;
      SELECT (company_handbook_admit_revision('${company}','${baseline}','fresh')).id;
      COMMIT; SELECT 'STALE_ADMISSION_COMMITTED';`);
    sessions.push(admitSecond);
    await until(() => {
      assert.ok(!admitSecond.ended, admitSecond.stderr);
      const row = activity(db, admitSecond.name);
      return row?.blockers.includes(publishPid) && row;
    }, 'old revision admission waiting behind publication');
    publishFirst.child.stdin.end(`SET LOCAL ROLE hsm_company_runtime; ${publish}; COMMIT;\nSELECT 'PUBLICATION_COMMITTED';\n`);
    await Promise.all([publishFirst.done, admitSecond.done]);
    assert.equal(publishFirst.status, 0, publishFirst.stderr);
    assert.ok(publishFirst.stdout.includes('PUBLICATION_COMMITTED'));
    assert.notEqual(admitSecond.status, 0, 'old revision admission unexpectedly committed');
    assert.match(admitSecond.stderr, /authoritative base changed or is missing/);
    const authority = sql(db, `BEGIN; SELECT company_set_tenant_context('${company}');
      SELECT generation||':'||(previous_revision_id='${baseline}')::text
      FROM company_handbook_revisions ORDER BY generation DESC LIMIT 1; COMMIT;`);
    assert.equal(authority, '2:true');
    t.diagnostic('observed stale fresh admission refuse after publication committed');
  } finally {
    for (const state of sessions) if (!state.ended) state.child.kill('SIGTERM');
    await Promise.all(sessions.map(state => state.done));
    if (cloned) {
      sql(admin, `SET statement_timeout='10s'; DROP DATABASE "${cloneName}";`);
      assert.equal(sql(admin, `SELECT count(*) FROM pg_database WHERE datname='${cloneName}';`), '0');
      t.diagnostic(`dropped disposable clone ${cloneName}; source untouched`);
    }
    rmSync(work, { recursive: true, force: true });
  }
});
