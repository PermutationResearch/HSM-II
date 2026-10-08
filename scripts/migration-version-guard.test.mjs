import { execFileSync, spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import test from 'node:test'
import assert from 'node:assert/strict'

import { duplicateVersions } from './migration-version-guard.mjs'

const SCRIPT = resolve(import.meta.dirname, 'migration-version-guard.mjs')

function withRepo(run) {
  const repo = mkdtempSync(join(tmpdir(), 'hsm-migration-version-guard-'))
  try {
    execFileSync('git', ['init', '--quiet', repo])
    mkdirSync(join(repo, 'migrations'))
    run(repo)
  } finally {
    rmSync(repo, { recursive: true, force: true })
  }
}

function guard(cwd, ...args) {
  return spawnSync('node', [SCRIPT, ...args], { cwd, encoding: 'utf8' })
}

test('versions shared by two sql files are reported, as sqlx parses them', () => {
  const duplicates = duplicateVersions([
    '20261001100000__human_only_decisions.sql',
    '20261001100000__trigger_delivery_state.sql',
    '20261001101000__operator_notice_targets.sql',
    'README.md',
  ])
  assert.deepEqual([...duplicates.keys()], ['20261001100000'])
  assert.deepEqual(duplicates.get('20261001100000'), [
    '20261001100000__human_only_decisions.sql',
    '20261001100000__trigger_delivery_state.sql',
  ])
})

test('distinct versions pass', () => {
  assert.equal(
    duplicateVersions(['20261001100000__a.sql', '20261006010000__b.sql']).size,
    0,
  )
})

test('--index fails on a staged duplicate and passes once it is renumbered', () => {
  withRepo((repo) => {
    writeFileSync(join(repo, 'migrations/20261001100000__human_only_decisions.sql'), 'SELECT 1;\n')
    writeFileSync(join(repo, 'migrations/20261001100000__trigger_delivery_state.sql'), 'SELECT 2;\n')
    execFileSync('git', ['add', 'migrations'], { cwd: repo })

    const red = guard(repo, '--index')
    assert.equal(red.status, 1, red.stderr)
    assert.match(red.stderr, /duplicate migration version 20261001100000/)

    execFileSync(
      'git',
      [
        'mv',
        'migrations/20261001100000__trigger_delivery_state.sql',
        'migrations/20261006010000__trigger_delivery_state.sql',
      ],
      { cwd: repo },
    )
    const green = guard(repo, '--index')
    assert.equal(green.status, 0, green.stderr)
  })
})

test('--index judges what is staged, not untracked files', () => {
  withRepo((repo) => {
    writeFileSync(join(repo, 'migrations/20261001100000__a.sql'), 'SELECT 1;\n')
    execFileSync('git', ['add', 'migrations'], { cwd: repo })
    writeFileSync(join(repo, 'migrations/20261001100000__b.sql'), 'SELECT 2;\n')
    assert.equal(guard(repo, '--index').status, 0)
    assert.equal(guard(repo, '--dir', join(repo, 'migrations')).status, 1)
  })
})

test('byte-identical files under two versions fail, with both names', () => {
  withRepo((repo) => {
    const body = 'CREATE TABLE t (id int);\n'
    writeFileSync(join(repo, 'migrations/20260808120000__run_fork.sql'), body)
    writeFileSync(join(repo, 'migrations/20260808130000__run_fork.sql'), body)
    const red = guard(repo, '--dir', join(repo, 'migrations'))
    assert.equal(red.status, 1, red.stderr)
    assert.match(red.stderr, /identical migration contents/)
    assert.match(red.stderr, /20260808120000__run_fork\.sql/)
    assert.match(red.stderr, /20260808130000__run_fork\.sql/)
  })
})

test('same-length files with different bytes pass the identical-content check', () => {
  withRepo((repo) => {
    writeFileSync(join(repo, 'migrations/20260808120000__a.sql'), 'CREATE TABLE a (id int);\n')
    writeFileSync(join(repo, 'migrations/20260808130000__b.sql'), 'CREATE TABLE b (id int);\n')
    assert.equal(guard(repo, '--dir', join(repo, 'migrations')).status, 0)
  })
})

test('--index fails on staged byte-identical files at two versions', () => {
  withRepo((repo) => {
    const body = 'CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql;\n'
    writeFileSync(join(repo, 'migrations/20261001030000__human_authority.sql'), body)
    writeFileSync(join(repo, 'migrations/20261003020000__human_authority.sql'), body)
    execFileSync('git', ['add', 'migrations'], { cwd: repo })
    const red = guard(repo, '--index')
    assert.equal(red.status, 1, red.stderr)
    assert.match(red.stderr, /identical migration contents/)
    execFileSync('git', ['rm', '--quiet', '-f', 'migrations/20261003020000__human_authority.sql'], { cwd: repo })
    assert.equal(guard(repo, '--index').status, 0)
  })
})
