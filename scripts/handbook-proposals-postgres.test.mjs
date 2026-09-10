// Opt-in, rollback-only tests against a local test database migrated through
// the existing review identity schema, but BEFORE the migration under test.
// No server startup, production data edits, or persistent migrations.
import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { revisionChecks } from './lib/handbook-revision-checks.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const migration = join(root, 'migrations/20260909010000__handbook_proposal_drafts.sql');
const revisionsMigration = join(root, 'migrations/20260909020000__handbook_revisions_and_vectors.sql');
const database = process.env.HSM_HANDBOOK_TEST_DATABASE_URL;
const digest = text => `sha256:${createHash('sha256').update(text).digest('hex')}`;
const literal = text => `'${text.replaceAll("'", "''")}'`;

function proposalFixture(work, bytes) {
  const cli = join(root, 'scripts/gestion-velora-knowledge.mjs');
  const snapshot = join(work, 'snapshot.json');
  const freezeArgs = [cli, 'freeze', '--out', snapshot];
  if (bytes) {
    const pack = join(work, 'pack');
    for (const path of ['BOARD_MINUTES_HANDBOOK.md', 'workflows/board-minutes.json',
      'policies/document-governance.json', 'policies/communication-approval.json',
      'approval-rules/consequential-actions.json']) {
      mkdirSync(dirname(join(pack, path)), { recursive: true });
      writeFileSync(join(pack, path), path.endsWith('.md') ? bytes.before : '{}\n');
    }
    freezeArgs.push('--pack', pack);
  }
  const receipt = JSON.parse(execFileSync(process.execPath, freezeArgs));
  const value = JSON.parse(readFileSync(snapshot, 'utf8'));
  const handbook = join(work, 'draft.md');
  const evidence = join(work, 'evidence.md');
  writeFileSync(handbook, bytes?.after ?? `${value.files[0].text}\nTest-only proposal: verify recipients before distribution.\n`);
  writeFileSync(evidence, 'Synthetic test evidence; not a customer outcome.\n');
  const proposal = join(work, 'proposal.json');
  execFileSync(process.execPath, [cli, 'propose', '--snapshot', snapshot,
    '--digest', receipt.snapshot_digest, '--handbook', handbook, '--evidence', evidence, '--out', proposal]);
  return readFileSync(proposal, 'utf8');
}

test('PostgreSQL handbook review, activation and pgvector retrieval preserve authority and exact bytes',
  { skip: !database && 'set HSM_HANDBOOK_TEST_DATABASE_URL to a migrated local *_test database' }, () => {
    const url = new URL(database);
    assert.ok(['localhost', '127.0.0.1', '[::1]'].includes(url.hostname), 'local test database only');
    assert.match(decodeURIComponent(url.pathname.slice(1)), /^(?:_sqlx_test_.+|[a-zA-Z0-9_]+_test)$/);
    const work = mkdtempSync(join(tmpdir(), 'hsm-handbook-db-'));
    try {
      const raw = proposalFixture(work);
      const value = JSON.parse(raw);
      const changed = structuredClone(value);
      changed.diff.text = 'misleading diff hiding the actual replacement\n';
      changed.diff.digest = digest(changed.diff.text);
      const forged = structuredClone(value);
      forged.approved_by = 'owner';
      const stale = structuredClone(value);
      stale.document.base_digest = digest('different base');
      const empty = structuredClone(value);
      empty.evidence.text = '  \n';
      empty.evidence.bytes = Buffer.byteLength(empty.evidence.text);
      empty.evidence.digest = digest(empty.evidence.text);
      const rawDuplicate = raw.replace('"status": "draft_not_approved",',
        '"status": "approved", "status": "draft_not_approved",');
      const company = '10101010-1111-4111-8111-111111111111';
      const task = '20202020-2222-4222-8222-222222222222';
      const run = '30303030-3333-4333-8333-333333333333';
      const token = '40404040-4444-4444-8444-444444444444';
      const key = '50505050-5555-4555-8555-555555555555';
      const foreign = '60606060-6666-4666-8666-666666666666';
      const reviewer = '70707070-7777-4777-8777-777777777777';
      const decisionKey = '80808080-8888-4888-8888-888888888888';
      // This is a synthetic credential seeded and removed within the transaction.
      const bearer = 'handbook-test-only-principal-bearer';
      const humanBearer = 'handbook-test-only-human-bearer';
      const call = (text = raw, options = {}) => {
        const args = [options.company ?? company, options.task ?? task, options.run ?? run,
          options.key ?? key, text, options.digest ?? digest(text), token,
          options.bearer ?? bearer, options.actor ?? 'handbook-test-agent'];
        return `SELECT public.company_handbook_submit_proposal(${args.map(literal).join(',')})`;
      };
      const refusal = (name, sql, expected) =>
        `SELECT pg_temp.expect_refusal(${literal(name)},${literal(sql)},${literal(expected)});`;
      const decide = (options = {}) => {
        const args = [literal(company),
          `(SELECT id FROM public.company_handbook_proposals WHERE company_id='${company}')`,
          ...[options.digest ?? digest(raw), options.snapshot ?? value.base_snapshot.digest,
            options.base ?? value.document.base_digest, options.key ?? decisionKey,
            options.decision ?? 'approved', options.token ?? reviewer,
            options.bearer ?? humanBearer, options.actor ?? 'handbook-test-reviewer',
            options.reason ?? 'Reviewed this exact synthetic change and its evidence.'].map(literal)];
        return `SELECT public.company_handbook_decide_proposal(${args.join(',')})`;
      };
      const edgeCases = [
        ['', '\n'], ['\n', ''], ['before', 'after'],
        ['\uFEFFé\r\nlast', '\uFEFFé\r\nupdated\r\n'],
        ['before\n', 'after'], ['before', 'after\n'], ['\n\n', '\r\n'],
      ];
      const byteCases = edgeCases.map(([before, after], index) => {
        const dir = join(work, `byte-case-${index}`);
        mkdirSync(dir);
        const exact = proposalFixture(dir, { before, after });
        return `${call(exact, { key: randomUUID() })};\nSELECT 'byte case ${index}: passed';`;
      }).join('\n');
      const revisions = revisionChecks({ company, task, run, token, reviewer, foreign,
        bearer, humanBearer, raw, value, digest, literal, refusal });
      const sql = `
BEGIN;
SET LOCAL lock_timeout='3s';
SET LOCAL statement_timeout='30s';
SET LOCAL standard_conforming_strings=on;
DO $test$ BEGIN
 IF to_regclass('public.company_handbook_proposals') IS NOT NULL THEN
   RAISE EXCEPTION 'this rollback-only source test requires a baseline before migration 20260909010000';
 END IF;
END $test$;
SET LOCAL ROLE hsm_company_migration_owner;
${existsSync(migration) ? readFileSync(migration, 'utf8') : ''}
${readFileSync(revisionsMigration, 'utf8')}
RESET ROLE;
CREATE FUNCTION pg_temp.expect_refusal(label text, command text, expected text)
RETURNS text LANGUAGE plpgsql AS $test$
DECLARE refused boolean := false;
BEGIN
  BEGIN EXECUTE command;
  EXCEPTION WHEN OTHERS THEN
    IF position(expected IN SQLERRM)=0 THEN
      RAISE EXCEPTION '%: unexpected refusal: %',label,SQLERRM;
    END IF;
    refused := true;
  END;
  IF NOT refused THEN RAISE EXCEPTION '%: request unexpectedly succeeded',label; END IF;
  RETURN label || ': passed';
END $test$;
INSERT INTO companies(id,slug,display_name) VALUES
('${company}','handbook-rollback-fixture','Handbook test'),
('${foreign}','handbook-rollback-foreign','Foreign test');
SELECT company_set_tenant_context('${company}');
INSERT INTO tasks(id,company_id,title,display_number) VALUES('${task}','${company}','Handbook test',1);
INSERT INTO agent_runs(id,company_id,task_id,external_system,status)
VALUES('${run}','${company}','${task}','hsm','success');
INSERT INTO company_agents(id,company_id,name,role,status)
VALUES('${token}','${company}','handbook-test-agent','worker','active');
INSERT INTO company_principal_tokens(id,company_id,principal,token_hash,created_by,principal_kind,principal_id)
VALUES('${token}','${company}','handbook-test-agent',
 encode(sha256(convert_to('${bearer}','UTF8')),'hex'),'test','company_agent','${token}');
SELECT format('SET LOCAL ROLE %I',pg_get_userbyid(relowner))
FROM pg_class WHERE oid='public.company_agents'::regclass
\\gexec
INSERT INTO company_agents(id,company_id,name,role,status)
VALUES('${reviewer}','${company}','handbook-test-reviewer','owner','active');
RESET ROLE;
INSERT INTO company_principal_tokens(id,company_id,principal,token_hash,created_by,principal_kind,principal_id)
VALUES('${reviewer}','${company}','handbook-test-reviewer',
 encode(sha256(convert_to('${humanBearer}','UTF8')),'hex'),'test','company_agent','${reviewer}');
SET LOCAL ROLE hsm_company_runtime;
${call()};
DO $test$
DECLARE stored public.company_handbook_proposals%ROWTYPE; replay uuid;
BEGIN
  SELECT * INTO STRICT stored FROM public.company_handbook_proposals WHERE company_id='${company}';
  IF stored.proposal_json IS DISTINCT FROM ${literal(raw)} OR
     stored.proposal_digest IS DISTINCT FROM '${digest(raw)}' OR
     stored.base_snapshot_digest IS DISTINCT FROM '${value.base_snapshot.digest}' OR
     stored.base_document_digest IS DISTINCT FROM '${value.document.base_digest}' OR
     stored.proposed_document_digest IS DISTINCT FROM '${value.document.proposed.digest}' OR
     stored.proposed_by IS DISTINCT FROM 'handbook-test-agent' OR
     stored.principal_token_id IS DISTINCT FROM '${token}'::uuid THEN
    RAISE EXCEPTION 'exact proposal or proposer identity was not retained';
  END IF;
  ${call()} INTO replay;
  IF replay IS DISTINCT FROM stored.id OR (SELECT count(*) FROM public.company_handbook_proposals)<>1 THEN
    RAISE EXCEPTION 'same submission created a duplicate';
  END IF;
END $test$;
SELECT 'exact retention and idempotent replay: passed';
${refusal('wrong bearer', call(raw, { bearer: 'wrong-test-only-bearer' }), 'valid bound principal bearer')}
${refusal('forged actor', call(raw, { actor: 'human-owner' }), 'valid bound principal bearer')}
${refusal('wrong tenant', call(raw, { company: foreign }), 'signed tenant context')}
${refusal('wrong task/run', call(raw, { run: foreign }), 'exact task/run')}
${refusal('outer digest mismatch', call(raw, { digest: digest('changed') }), 'proposal integrity')}
${refusal('misleading rehashed diff', call(JSON.stringify(changed)), 'proposal integrity')}
${refusal('forged approval field', call(JSON.stringify(forged)), 'proposal integrity')}
${refusal('stale base digest', call(JSON.stringify(stale)), 'proposal integrity')}
${refusal('empty evidence', call(JSON.stringify(empty)), 'proposal integrity')}
${refusal('duplicate JSON fields', call(rawDuplicate), 'proposal integrity')}
${refusal('replay key changed bytes', call(raw + '\n'), 'different immutable proposal')}
${refusal('direct draft insertion', "INSERT INTO public.company_handbook_proposals SELECT * FROM public.company_handbook_proposals", 'permission denied')}
${refusal('direct draft rewrite', "UPDATE public.company_handbook_proposals SET proposed_by='forged'", 'permission denied')}
${refusal('direct draft deletion', "DELETE FROM public.company_handbook_proposals", 'permission denied')}
${refusal('owner agent without human attestation', decide(), 'live human owner/admin bearer')}
RESET ROLE;
INSERT INTO user_identities(id,company_id,provider,provider_user_id)
VALUES('${reviewer}','${company}','test-human','handbook-reviewer');
INSERT INTO company_roles(id,company_id,role_key,display_name)
VALUES('${reviewer}','${company}','owner','Owner');
INSERT INTO company_role_bindings(id,company_id,role_id,principal_type,principal_ref)
SELECT '${reviewer}','${company}','${reviewer}','user',internal_user_id::text
FROM user_identities WHERE id='${reviewer}';
INSERT INTO company_review_human_authorities(company_id,principal_token_id,company_agent_id,
 principal_name,principal_role,token_hash,user_identity_id,role_binding_id,user_role_key,attested_by)
VALUES('${company}','${reviewer}','${reviewer}','handbook-test-reviewer','owner',
 encode(sha256(convert_to('${humanBearer}','UTF8')),'hex'),'${reviewer}','${reviewer}','owner','test-fixture');
SET LOCAL ROLE hsm_company_runtime;
${refusal('decision forged bearer', decide({ bearer }), 'live human owner/admin bearer')}
${refusal('decision forged reviewer', decide({ actor: 'handbook-test-agent' }), 'live human owner/admin bearer')}
${refusal('decision wrong proposal digest', decide({ digest: digest('wrong') }), 'exact proposal and base revision')}
${refusal('decision wrong snapshot digest', decide({ snapshot: digest('wrong') }), 'exact proposal and base revision')}
${refusal('decision wrong base revision', decide({ base: digest('wrong') }), 'exact proposal and base revision')}
${refusal('decision reason padded beyond byte bound', decide({ reason: ' '.repeat(4096) + 'x' }), 'bounded reason')}
${refusal('decision reason is only whitespace', decide({ reason: '\n\t\uFEFF ' }), 'bounded reason')}
${revisions.before}
${decide()};
DO $test$
DECLARE stored public.company_handbook_decisions%ROWTYPE; replay uuid;
BEGIN
 SELECT * INTO STRICT stored FROM public.company_handbook_decisions WHERE company_id='${company}';
 IF stored.proposal_digest IS DISTINCT FROM '${digest(raw)}' OR
    stored.base_snapshot_digest IS DISTINCT FROM '${value.base_snapshot.digest}' OR
    stored.base_document_digest IS DISTINCT FROM '${value.document.base_digest}' OR
    stored.proposed_document_digest IS DISTINCT FROM '${value.document.proposed.digest}' OR
    stored.decided_principal_token_id IS DISTINCT FROM '${reviewer}'::uuid OR
    stored.decided_by IS DISTINCT FROM 'handbook-test-reviewer' OR
    stored.decision IS DISTINCT FROM 'approved' THEN
   RAISE EXCEPTION 'decision not bound to exact proposal and authenticated human';
 END IF;
 ${decide()} INTO replay;
 IF replay IS DISTINCT FROM stored.id OR (SELECT count(*) FROM public.company_handbook_decisions)<>1 THEN
   RAISE EXCEPTION 'decision replay duplicated approval';
 END IF;
 IF EXISTS(SELECT 1 FROM public.company_handbook_proposals WHERE
     proposal_json::jsonb->>'status' IS DISTINCT FROM 'draft_not_approved') THEN
   RAISE EXCEPTION 'decision rewrote the original draft';
 END IF;
END $test$;
SELECT 'exact human decision and idempotent replay: passed';
${refusal('decision key changed reason', decide({ reason: 'Different reason.' }), 'different immutable decision')}
${refusal('decision key changed decision', decide({ decision: 'rejected' }), 'different immutable decision')}
${refusal('second decision key for same proposal', decide({ key: foreign }), 'already has a decision')}
${refusal('direct approval insertion', 'INSERT INTO public.company_handbook_decisions SELECT * FROM public.company_handbook_decisions', 'permission denied')}
${refusal('direct approval rewrite', "UPDATE public.company_handbook_decisions SET decision='rejected'", 'permission denied')}
${refusal('direct approval deletion', 'DELETE FROM public.company_handbook_decisions', 'permission denied')}
${revisions.after}
RESET ROLE;
SELECT public.company_review_revoke_human_authority('${company}','${reviewer}',
 'test-fixture','Synthetic reviewer revocation','{}'::jsonb);
SET LOCAL ROLE hsm_company_runtime;
${refusal('revoked human cannot replay decision', decide(), 'live human owner/admin bearer')}
DO $test$ BEGIN
 IF (SELECT count(*) FROM public.company_handbook_decisions WHERE company_id='${company}' AND decision='approved')<>1 THEN
   RAISE EXCEPTION 'revocation must not erase the historical decision';
 END IF;
END $test$;
SELECT 'historical decision survives reviewer revocation: passed';
${byteCases}
SELECT company_set_tenant_context('${foreign}');
DO $test$ BEGIN
 IF EXISTS(SELECT 1 FROM public.company_handbook_proposals) OR
    EXISTS(SELECT 1 FROM public.company_handbook_decisions) OR
    EXISTS(SELECT 1 FROM public.company_handbook_revisions) OR
    EXISTS(SELECT 1 FROM public.company_handbook_embeddings) THEN
   RAISE EXCEPTION 'foreign tenant read handbook review records';
 END IF;
END $test$;
SELECT 'foreign tenant reads no handbook review records: passed';
RESET ROLE;
ROLLBACK;
`;
      const result = spawnSync(process.env.HSM_PSQL_BIN ?? 'psql',
        ['-X', '-q', '-A', '-t', '-v', 'ON_ERROR_STOP=1', '-d', database],
        { input: sql, encoding: 'utf8', timeout: 90_000, maxBuffer: 512 * 1024 });
      assert.equal(result.status, 0, result.stderr);
      assert.ifError(result.error);
      assert.equal((result.stdout.match(/: passed/g) ?? []).length,
        33 + edgeCases.length + revisions.checks, result.stdout);
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  });
