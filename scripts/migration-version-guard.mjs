#!/usr/bin/env node
//! Refuse two migration files that share one sqlx version.
//!
//! sqlx keys `_sqlx_migrations` on the numeric filename prefix and neither the
//! `migrate!` macro nor the runtime migrator rejects a duplicate up front:
//!   * a fresh database applies the first file, then fails the second on the
//!     `_sqlx_migrations` primary key, so every `#[sqlx::test]` fails setup;
//!   * a database that already applied one of the pair fails startup with
//!     `VersionMismatch`, because the other file's checksum differs.
//! It happened on 2026-08-06 (20260806120000) and again on 2026-10-06, when a
//! merge brought `20261001100000__trigger_delivery_state.sql` next to the
//! already-published `20261001100000__human_only_decisions.sql`.
//!
//! `scripts/shared-tree-doctor.mjs` has the same check, but only CI ran it, and
//! it walks the whole Rust tree. This guard reads one directory listing or the
//! Git index, so the commit and merge hooks can afford to block on it.
//!
//! Ordering is deliberately NOT checked. sqlx applies any version missing from
//! `_sqlx_migrations` regardless of position, and the provenance guard
//! (crates/company-os-core/src/migration_provenance.rs) judges publication on
//! origin/main, not order.
//!
//! USAGE
//!   node scripts/migration-version-guard.mjs            # working-tree migrations/
//!   node scripts/migration-version-guard.mjs --index    # staged tree (commit/merge hooks)
//!   node scripts/migration-version-guard.mjs --dir <path>

import { execFileSync } from 'node:child_process'
import { existsSync, readdirSync } from 'node:fs'
import { basename, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

/// Map each version used by more than one `.sql` file to those file names.
export function duplicateVersions(fileNames) {
  const byVersion = new Map()
  for (const name of fileNames) {
    if (!name.endsWith('.sql')) continue
    const version = name.split('_')[0]
    if (!/^\d+$/.test(version)) continue
    if (!byVersion.has(version)) byVersion.set(version, [])
    byVersion.get(version).push(name)
  }
  return new Map([...byVersion].filter(([, names]) => names.length > 1))
}

function stagedMigrationNames(cwd) {
  const top = execFileSync('git', ['rev-parse', '--show-toplevel'], { cwd, encoding: 'utf8' }).trim()
  const listing = execFileSync('git', ['ls-files', '-z', '--', 'migrations/'], {
    cwd: top,
    encoding: 'utf8',
  })
  return listing
    .split('\0')
    .filter((path) => /^migrations\/[^/]+$/.test(path))
    .map((path) => basename(path))
}

function directoryMigrationNames(dir) {
  return existsSync(dir) ? readdirSync(dir) : []
}

function main(argv) {
  const repoRoot = resolve(import.meta.dirname, '..')
  let names
  let source
  if (argv.includes('--index')) {
    names = stagedMigrationNames(process.cwd())
    source = 'the Git index'
  } else {
    const at = argv.indexOf('--dir')
    const dir = at >= 0 && argv[at + 1] ? resolve(argv[at + 1]) : resolve(repoRoot, 'migrations')
    names = directoryMigrationNames(dir)
    source = dir
  }
  const duplicates = duplicateVersions(names)
  if (duplicates.size === 0) return 0
  for (const [version, files] of duplicates) {
    process.stderr.write(
      `duplicate migration version ${version} in ${source}: ${files.join(', ')}\n`,
    )
  }
  process.stderr.write(
    'sqlx keys _sqlx_migrations on this prefix: fresh databases fail on the primary key and '
      + 'migrated databases fail with VersionMismatch. Renumber the file that is not on '
      + 'origin/main (never rename one that a shared database already applied).\n',
  )
  return 1
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  process.exit(main(process.argv.slice(2)))
}
