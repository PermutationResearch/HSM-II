#!/usr/bin/env node
//! Refuse two migration files that share one sqlx version, and two files whose
//! bytes are identical under different versions.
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
//! Identical bytes under two versions are refused too. sqlx applies both, so the
//! second copy recreates what the first made and fails (CREATE FUNCTION without
//! OR REPLACE, CREATE TABLE). Merging PR #48 on 2026-10-07 brought back a run-fork
//! copy at 20260808120000 and a human-authority copy at 20261003020000 this way.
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
import { createHash } from 'node:crypto'
import { existsSync, readFileSync, readdirSync } from 'node:fs'
import { basename, join, resolve } from 'node:path'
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

/// Map each content digest used by more than one `.sql` file to those file names.
/// `entries` pairs a file name with a digest of its bytes (any stable digest).
export function identicalContents(entries) {
  const byDigest = new Map()
  for (const { name, digest } of entries) {
    if (!name.endsWith('.sql')) continue
    if (!byDigest.has(digest)) byDigest.set(digest, [])
    byDigest.get(digest).push(name)
  }
  return new Map([...byDigest].filter(([, names]) => names.length > 1))
}

/// Staged migrations as `{ name, digest }`, where the digest is the Git blob id
/// the index holds, so the commit hook reads no file contents.
function stagedMigrations(cwd) {
  const top = execFileSync('git', ['rev-parse', '--show-toplevel'], { cwd, encoding: 'utf8' }).trim()
  const listing = execFileSync('git', ['ls-files', '-s', '-z', '--', 'migrations/'], {
    cwd: top,
    encoding: 'utf8',
  })
  // Each record is "<mode> <blob> <stage>\t<path>".
  return listing
    .split('\0')
    .map((record) => record.match(/^\d+ ([0-9a-f]+) \d+\t(migrations\/[^/]+)$/))
    .filter((match) => match !== null)
    .map(([, digest, path]) => ({ name: basename(path), digest }))
}

/// Working-tree migrations as `{ name, digest }`, digesting each file's bytes.
function directoryMigrations(dir) {
  if (!existsSync(dir)) return []
  return readdirSync(dir)
    .filter((name) => name.endsWith('.sql'))
    .map((name) => ({
      name,
      digest: createHash('sha256').update(readFileSync(join(dir, name))).digest('hex'),
    }))
}

function main(argv) {
  const repoRoot = resolve(import.meta.dirname, '..')
  let entries
  let source
  if (argv.includes('--index')) {
    entries = stagedMigrations(process.cwd())
    source = 'the Git index'
  } else {
    const at = argv.indexOf('--dir')
    const dir = at >= 0 && argv[at + 1] ? resolve(argv[at + 1]) : resolve(repoRoot, 'migrations')
    entries = directoryMigrations(dir)
    source = dir
  }
  const duplicates = duplicateVersions(entries.map((entry) => entry.name))
  const identical = identicalContents(entries)
  if (duplicates.size === 0 && identical.size === 0) return 0
  for (const [version, files] of duplicates) {
    process.stderr.write(
      `duplicate migration version ${version} in ${source}: ${files.join(', ')}\n`,
    )
  }
  if (duplicates.size > 0) {
    process.stderr.write(
      'sqlx keys _sqlx_migrations on this prefix: fresh databases fail on the primary key and '
        + 'migrated databases fail with VersionMismatch. Renumber the file that is not on '
        + 'origin/main (never rename one that a shared database already applied).\n',
    )
  }
  for (const files of identical.values()) {
    process.stderr.write(
      `identical migration contents in ${source}: ${files.join(', ')}\n`,
    )
  }
  if (identical.size > 0) {
    process.stderr.write(
      'sqlx applies each version, so the second copy recreates what the first made and fails. '
        + 'Remove the copy that no shared database applied; a database that did apply it needs the '
        + 'ledger repair in docs/company-os/MIGRATION_DUPLICATE_REPAIR.md.\n',
    )
  }
  return 1
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  process.exit(main(process.argv.slice(2)))
}
