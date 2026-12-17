// node --test scripts/ledger-column-guard.test.mjs
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { readdirSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

import { deriveLedgers, violations } from './ledger-column-guard.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const guard = join(here, 'ledger-column-guard.mjs')
const migrations = join(here, '..', 'migrations')

function run(...files) {
  const result = spawnSync(process.execPath, [guard, ...files.map((name) => join(migrations, name))], { encoding: 'utf8' })
  return { status: result.status, stderr: result.stderr }
}

// The three times this happened, and the migrations that rebased each ledger.
const incidents = [
  ['20260823030000__company_operating_definitions_and_resilience_episodes.sql', 'companies'],
  ['20260901020000__agent_runs_durable_cancel_and_reclaim_dead_letter.sql', 'agent_runs_stored'],
  ['20260927010000__memory_embedding_revision_fences.sql', 'company_memory_entries_stored'],
]
const rebases = [
  '20260904080000__company_lifecycle.sql',
  '20260905020000__run_ledger_rebase_after_durable_cancel_columns.sql',
  '20261013120000__memory_entry_ledger_rebase_after_embedding_identity_columns.sql',
]

test('each historical column change without a rebase fails, naming its table', () => {
  for (const [file, table] of incidents) {
    const result = run(file)
    assert.equal(result.status, 1, `${file} should fail`)
    assert.match(result.stderr, new RegExp(`adds a column on ${table}, whose ledger`), result.stderr)
  }
})

test('the migrations that rebased those ledgers pass', () => {
  assert.deepEqual(run(...rebases), { status: 0, stderr: '' })
})

test('across every existing migration, only the three incidents are flagged', () => {
  const all = readdirSync(migrations).filter((name) => /^\d+__.*\.sql$/.test(name))
  const flagged = run(...all).stderr.split('\n').filter(Boolean).map((line) => line.split(':')[0].split('/').pop())
  assert.deepEqual(flagged, incidents.map(([file]) => file))
})

// A minimal whole-row ledger on table t, created by migration 0002.
const ledgerSql = `
CREATE OR REPLACE FUNCTION public.t_append_transition(p_from JSONB, p_to JSONB) RETURNS VOID
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO public.t_events(from_snapshot, snapshot) VALUES (p_from, p_to);
END
$$;
CREATE OR REPLACE FUNCTION public.t_before_update() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM public.t_append_transition(to_jsonb(OLD), to_jsonb(NEW));
    RETURN NEW;
END
$$;
CREATE TRIGGER t_before_update BEFORE UPDATE ON public.t
    FOR EACH ROW EXECUTE FUNCTION public.t_before_update();
`
const ledgers = deriveLedgers([{ name: '0002__t_ledger.sql', sql: ledgerSql }])
const later = '0003__change.sql'

test('a whole-row ledger is derived from its trigger and append function', () => {
  assert.deepEqual(ledgers.get('t'), { events: 't_events', appendFn: 't_append_transition', since: '0002__t_ledger.sql' })
})

test('adding, dropping, renaming or retyping a ledger column fails', () => {
  for (const sql of [
    'ALTER TABLE public.t ADD COLUMN extra TEXT;',
    'ALTER TABLE t ADD COLUMN IF NOT EXISTS extra TEXT, ADD COLUMN other INT;',
    'ALTER TABLE t DROP COLUMN old;',
    'ALTER TABLE t RENAME COLUMN a TO b;',
    'ALTER TABLE t ALTER COLUMN a TYPE BIGINT;',
  ]) {
    assert.equal(violations(sql, ledgers, later).length, 1, sql)
  }
})

test('constraint, default and nullability changes do not', () => {
  for (const sql of [
    'ALTER TABLE t ADD CONSTRAINT t_chk CHECK (a > 0);',
    'ALTER TABLE t DROP CONSTRAINT IF EXISTS t_chk;',
    'ALTER TABLE t ALTER COLUMN a SET DEFAULT 1;',
    'ALTER TABLE t ALTER COLUMN a DROP NOT NULL;',
    'ALTER TABLE t ENABLE ROW LEVEL SECURITY;',
  ]) {
    assert.deepEqual(violations(sql, ledgers, later), [], sql)
  }
})

test('a rebase in the same migration, or a stated exception, passes', () => {
  const change = 'ALTER TABLE t ADD COLUMN extra TEXT;\n'
  assert.deepEqual(violations(`${change}INSERT INTO t_events(from_snapshot, snapshot) SELECT NULL, to_jsonb(t) FROM t;`, ledgers, later), [])
  assert.deepEqual(violations(`${change}SELECT public.t_append_transition(NULL, NULL);`, ledgers, later), [])
  assert.deepEqual(violations(`-- ledger-rebase: not needed: t_normalize drops extra\n${change}`, ledgers, later), [])
  assert.equal(violations(`-- ledger-rebase: not needed:\n${change}`, ledgers, later).length, 1, 'an exception needs a reason')
})

test('other tables, and changes made before the ledger existed, pass', () => {
  assert.deepEqual(violations('ALTER TABLE u ADD COLUMN extra TEXT;', ledgers, later), [])
  assert.deepEqual(violations('ALTER TABLE t ADD COLUMN extra TEXT;', ledgers, '0001__early.sql'), [])
})

test('a ledger narrowed to named keys is not whole-row; one that copies the row is', () => {
  const narrowed = ledgerSql
    .replace('to_jsonb(OLD), to_jsonb(NEW)', "public.t_snapshot('t', to_jsonb(OLD)), NULL")
    .concat(`CREATE OR REPLACE FUNCTION public.t_snapshot(p_kind TEXT, p_row JSONB) RETURNS JSONB LANGUAGE sql AS $$
    SELECT jsonb_build_object('id', p_row -> 'id')
$$;`)
  assert.equal(deriveLedgers([{ name: '0002__t.sql', sql: narrowed }]).has('t'), false)

  const copied = ledgerSql.replace('INSERT INTO', 'PERFORM public.t_normalize(p_from); INSERT INTO')
    .concat(`CREATE OR REPLACE FUNCTION public.t_normalize(p_snapshot JSONB) RETURNS JSONB LANGUAGE plpgsql AS $$
DECLARE normalized JSONB;
BEGIN
    normalized := p_snapshot;
    RETURN jsonb_build_object('wrapped', normalized);
END
$$;`)
  assert.equal(deriveLedgers([{ name: '0002__t.sql', sql: copied }]).has('t'), true)
})
