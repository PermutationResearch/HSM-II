#!/usr/bin/env node
//! Detect the breakages that one agent session inflicts on every other session
//! sharing this working tree.
//!
//! WHY THIS EXISTS
//!
//! Several sessions work in ONE checkout. Work that is uncommitted is invisible
//! to everyone else right up until it breaks them, and when it breaks them there
//! is no attribution signal — the failure surfaces in whatever module the *other*
//! session happened to touch last. On 2026-08-06 that happened three times in one
//! day, and each cost more diagnosis time than the engineering it interrupted:
//!
//!   1. `pub mod event_signatures;` was declared before the file existed, so the
//!      whole crate stopped compiling for every session.
//!   2. Two migrations were created with the identical version 20260806120000.
//!      sqlx keys `_sqlx_migrations` on that numeric prefix, so EVERY `sqlx::test`
//!      in the repo failed setup with a duplicate-key error.
//!   3. An untracked migration revoked a runtime grant, so an unrelated
//!      adversarial test failed 42501 and read as a regression in the module that
//!      had just been edited.
//!
//! Each is mechanically detectable in under a second, which is the entire point:
//! the cost is not the mistake, it is the hours spent proving whose it was.
//!
//! USAGE
//!   node scripts/shared-tree-doctor.mjs            # human summary, exit 1 on FATAL
//!   node scripts/shared-tree-doctor.mjs --json     # machine readable
//!   node scripts/shared-tree-doctor.mjs --attribute # add the dirty-file inventory
//!
//! FATAL findings break other sessions right now. WARN findings are invisible
//! state that will be misattributed later.

import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs'
import { join, resolve } from 'node:path'

const root = resolve(import.meta.dirname, '..')
const args = new Set(process.argv.slice(2))
const asJson = args.has('--json')
const withAttribution = args.has('--attribute')

const findings = []
const add = (severity, check, message, detail = {}) =>
  findings.push({ severity, check, message, ...detail })

function git(...argv) {
  try {
    return execFileSync('git', argv, { cwd: root, encoding: 'utf8' })
  } catch {
    return ''
  }
}

function rustFiles(dir) {
  if (!existsSync(dir)) return []
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) return rustFiles(path)
    return entry.isFile() && entry.name.endsWith('.rs') ? [path] : []
  })
}

// ---------------------------------------------------------------------------
// CHECK 1 — duplicate migration versions (breaks every sqlx::test repo-wide)
// ---------------------------------------------------------------------------
const migrationsDir = join(root, 'migrations')
const migrationFiles = existsSync(migrationsDir)
  ? readdirSync(migrationsDir).filter((name) => name.endsWith('.sql'))
  : []
const byVersion = new Map()
for (const name of migrationFiles) {
  const version = name.split('__')[0]
  if (!/^\d+$/.test(version)) {
    add('warn', 'migration-version-shape', `migration filename has no numeric version prefix: ${name}`)
    continue
  }
  if (!byVersion.has(version)) byVersion.set(version, [])
  byVersion.get(version).push(name)
}
for (const [version, names] of byVersion) {
  if (names.length > 1) {
    add(
      'fatal',
      'duplicate-migration-version',
      `migration version ${version} is used by ${names.length} files; sqlx keys _sqlx_migrations on `
      + 'this prefix, so EVERY sqlx::test in the repo will fail setup with a duplicate-key error',
      { version, files: names },
    )
  }
}

// ---------------------------------------------------------------------------
// CHECK 2 — `mod x;` declared without a backing file (breaks the build)
// ---------------------------------------------------------------------------
// Rust module resolution is not "look next to the file". Two things make a
// naive check produce false alarms, and a checker that cries wolf gets ignored:
//
//   * INLINE NESTING. `agent_runs.rs` containing `mod tests { mod foo; }`
//     resolves foo to `agent_runs/tests/foo.rs`, not `agent_runs/foo.rs`. The
//     inline module stack is part of the path, so it is tracked here.
//   * REACHABILITY. `src/investigation/mod.rs` has dangling declarations, but
//     nothing declares `mod investigation`, so it is never compiled and cannot
//     break anyone. Only files reachable from a crate root are checked.
//
// `#[path = "..."]` overrides resolution entirely and is skipped rather than
// guessed at.
const declPattern =
  /^([ \t]*)(?:pub(?:\([^)]*\))?[ \t]+)?mod[ \t]+([A-Za-z0-9_]+)[ \t]*(;|\{)/gm

// Resolve every `mod` declaration in one file, honouring inline nesting.
// Returns { out: [{name, line, dir}], inlineOpens } where dir is the directory
// a non-inline declaration resolves against.
function declarationsIn(file, source) {
  const isRootLike = /\/(mod|lib|main)\.rs$/.test(file)
  const baseDir = isRootLike ? file.replace(/\/[^/]+\.rs$/, '') : file.replace(/\.rs$/, '')
  const lines = source.split('\n')
  const out = []
  // Track inline `mod x {` scopes by brace depth so nested declarations know
  // which directory segment they sit under.
  const scopes = []
  let depth = 0
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i]
    const match = /^[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?mod[ \t]+([A-Za-z0-9_]+)[ \t]*(;|\{)/.exec(line)
    if (match) {
      const previous = (lines[i - 1] ?? '').trim()
      if (!previous.startsWith('#[path')) {
        if (match[2] === ';') {
          out.push({
            name: match[1],
            line: i + 1,
            dir: join(baseDir, ...scopes.map((scope) => scope.name)),
          })
        } else {
          scopes.push({ name: match[1], depth })
        }
      }
    }
    for (const char of line.replace(/\/\/.*$/, '')) {
      if (char === '{') depth += 1
      else if (char === '}') {
        depth -= 1
        while (scopes.length > 0 && scopes[scopes.length - 1].depth >= depth) scopes.pop()
      }
    }
  }
  return out
}

// Reachability: walk `mod` declarations from every crate root.
const crateRoots = [
  join(root, 'src/lib.rs'),
  join(root, 'src/main.rs'),
  ...rustFiles(join(root, 'src/bin')),
  ...(existsSync(join(root, 'crates'))
    ? readdirSync(join(root, 'crates'), { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .flatMap((entry) => [
        join(root, 'crates', entry.name, 'src/lib.rs'),
        join(root, 'crates', entry.name, 'src/main.rs'),
      ])
    : []),
].filter((path) => existsSync(path))

const reachable = new Set()
const queue = [...crateRoots]
const dangling = []
while (queue.length > 0) {
  const file = queue.pop()
  if (reachable.has(file)) continue
  reachable.add(file)
  let source
  try {
    source = readFileSync(file, 'utf8')
  } catch {
    continue
  }
  for (const decl of declarationsIn(file, source)) {
    const candidates = [join(decl.dir, `${decl.name}.rs`), join(decl.dir, decl.name, 'mod.rs')]
    const resolved = candidates.find((candidate) => existsSync(candidate))
    if (resolved) queue.push(resolved)
    else dangling.push({ file, decl, candidates })
  }
}
for (const { file, decl, candidates } of dangling) {
  add(
    'fatal',
    'module-declared-without-file',
    `${file.replace(`${root}/`, '')}:${decl.line} declares \`mod ${decl.name};\` but neither `
    + `${candidates[0].replace(`${root}/`, '')} nor ${candidates[1].replace(`${root}/`, '')} exists — `
    + 'this file IS reachable from a crate root, so the build is broken for every session',
    { module: decl.name, file: file.replace(`${root}/`, ''), line: decl.line },
  )
}

// ---------------------------------------------------------------------------
// CHECK 3 — untracked migrations (invisible schema change; misattributed later)
// ---------------------------------------------------------------------------
const porcelain = git('status', '--porcelain').split('\n').filter(Boolean)
const untrackedMigrations = porcelain
  .filter((line) => line.startsWith('??') && line.includes('migrations/'))
  .map((line) => line.slice(3).trim())
for (const path of untrackedMigrations) {
  add(
    'warn',
    'untracked-migration',
    `${path} is untracked. If it has been applied to a shared database, other sessions see its `
    + 'schema effects with no way to attribute them, and a fresh checkout does not get them at all',
    { file: path },
  )
}

// ---------------------------------------------------------------------------
// CHECK 4 — a branch-gating workflow that is not on the default branch
//
// Bead hsm-i75c. A branch push/PR workflow that exists only on a feature branch
// does not yet gate the default branch. GitHub does resolve `push` workflows
// from the pushed ref, though, including tag-filtered release workflows that
// are not on the default branch. Do not report those as unregistered: that was
// a false positive for hsm-agent-release.yml.
//
// WARN, not FATAL, deliberately: a branch that ADDS a workflow legitimately has
// it absent from main until it lands, and failing that would make new workflows
// unlandable. This is exactly "invisible state that will be misattributed
// later" — you believe you are gated and you are not.
// ---------------------------------------------------------------------------
const workflowsDir = join(root, '.github', 'workflows')
const defaultBranch = (() => {
  const head = git('symbolic-ref', '--quiet', 'refs/remotes/origin/HEAD').trim()
  if (head) return head.replace('refs/remotes/', '')
  return git('rev-parse', '--verify', '--quiet', 'origin/main').trim() ? 'origin/main' : ''
})()

function pushIsTagOnly(source) {
  const lines = source.split('\n')
  const start = lines.findIndex((line) => /^\s{2}push:\s*(?:#.*)?$/.test(line))
  if (start === -1) return false
  const block = []
  for (const line of lines.slice(start + 1)) {
    if (/^\s{2}\S[^:]*:/.test(line)) break
    block.push(line)
  }
  const body = block.join('\n')
  const hasTags = /^\s{4}tags(?:-ignore)?:/m.test(body)
  const hasBranches = /^\s{4}branches(?:-ignore)?:/m.test(body)
  return hasTags && !hasBranches
}

if (defaultBranch && existsSync(workflowsDir)) {
  const onDefault = new Set(
    git('ls-tree', '--name-only', defaultBranch, '.github/workflows/')
      .split('\n')
      .filter(Boolean)
      .map((path) => path.split('/').pop()),
  )
  const workflows = readdirSync(workflowsDir).filter(
    (name) => name.endsWith('.yml') || name.endsWith('.yaml'),
  )
  for (const name of workflows) {
    if (onDefault.has(name)) continue
    // Only workflows that claim to gate on repository events. A
    // workflow_dispatch- or schedule-only lane is not silently failing to gate.
    const source = readFileSync(join(workflowsDir, name), 'utf8')
    const hasPullRequest = /^on:.*\bpull_request\b/m.test(source)
      || /^\s{2}pull_request:/m.test(source)
    const hasPush = /^on:.*\bpush\b/m.test(source) || /^\s{2}push:/m.test(source)
    const gatesOn = hasPullRequest || (hasPush && !pushIsTagOnly(source))
    if (!gatesOn) continue
    add(
      'warn',
      'workflow-absent-from-default-branch',
      `.github/workflows/${name} declares branch push/pull_request gating but does not exist on `
      + `${defaultBranch}. It may run for an eligible feature ref, but it does not gate the `
      + `default branch until it lands on ${defaultBranch}`,
      { file: `.github/workflows/${name}`, default_branch: defaultBranch },
    )
  }
}

// ---------------------------------------------------------------------------
// CHECK 5 — attribution inventory (who is holding what, right now)
// ---------------------------------------------------------------------------
if (withAttribution) {
  const dirty = porcelain.map((line) => ({
    status: line.slice(0, 2).trim(),
    path: line.slice(3).trim(),
  }))
  add('info', 'dirty-inventory', `${dirty.length} paths are dirty or untracked in this shared tree`, {
    dirty,
  })
}

// ---------------------------------------------------------------------------
const fatal = findings.filter((finding) => finding.severity === 'fatal')
const warn = findings.filter((finding) => finding.severity === 'warn')

if (asJson) {
  console.log(JSON.stringify({
    schema: 'hsm.shared-tree-doctor.v1',
    fatal: fatal.length,
    warn: warn.length,
    findings,
  }, null, 2))
} else if (findings.length === 0) {
  console.log('shared-tree-doctor: clean — no cross-session breakage detected')
} else {
  for (const finding of findings) {
    if (finding.severity === 'info') continue
    console.log(`[${finding.severity.toUpperCase()}] ${finding.check}: ${finding.message}`)
    if (finding.files) for (const file of finding.files) console.log(`    ${file}`)
  }
  console.log(`\nshared-tree-doctor: ${fatal.length} fatal, ${warn.length} warning`)
}

process.exit(fatal.length > 0 ? 1 : 0)
