import { execFileSync } from 'node:child_process'
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import test from 'node:test'
import assert from 'node:assert/strict'

const root = resolve(import.meta.dirname, '..')
const SCRIPT = 'scripts/shared-tree-doctor.mjs'

// Every check here is proven by BREAKING the tree and demanding the doctor
// notices — the same discipline the mutation-auth gate uses. A doctor that
// cannot be made to fail is decoration, and the whole point of this one is to
// stop cross-session breakage being diagnosed by hand.
function withTree(build, run) {
  const fixture = mkdtempSync(join(tmpdir(), 'hsm-shared-tree-doctor-'))
  try {
    mkdirSync(join(fixture, 'scripts'), { recursive: true })
    cpSync(join(root, SCRIPT), join(fixture, SCRIPT))
    mkdirSync(join(fixture, 'migrations'), { recursive: true })
    mkdirSync(join(fixture, 'src'), { recursive: true })
    // A minimal but REAL crate root: the reachability walk starts here, so a
    // fixture without it would make check 2 vacuously pass.
    writeFileSync(join(fixture, 'src/lib.rs'), 'pub mod present;\n')
    writeFileSync(join(fixture, 'src/present.rs'), '// present\n')
    writeFileSync(join(fixture, 'migrations/20260101000000__base.sql'), 'SELECT 1;\n')
    build(fixture)
    run(runDoctor(fixture))
  } finally {
    rmSync(fixture, { recursive: true, force: true })
  }
}

function runDoctor(cwd) {
  const result = execFileSync('node', [join(cwd, SCRIPT), '--json'], {
    cwd,
    encoding: 'utf8',
    // The doctor exits 1 on fatal findings; that is the signal under test.
    ...{ },
  })
  return JSON.parse(result)
}

function runDoctorExpectingFailure(cwd) {
  try {
    execFileSync('node', [join(cwd, SCRIPT), '--json'], { cwd, encoding: 'utf8' })
    return null
  } catch (error) {
    return JSON.parse(error.stdout)
  }
}

function writeFile(fixture, path, contents) {
  const target = join(fixture, path)
  mkdirSync(dirname(target), { recursive: true })
  writeFileSync(target, contents)
}

test('a clean tree reports no findings', () => {
  withTree(() => {}, (report) => {
    assert.equal(report.fatal, 0, JSON.stringify(report.findings))
    assert.equal(report.warn, 0, JSON.stringify(report.findings))
  })
})

test('duplicate migration versions are fatal (incident 2: every sqlx test broke)', () => {
  const fixture = mkdtempSync(join(tmpdir(), 'hsm-shared-tree-doctor-'))
  try {
    mkdirSync(join(fixture, 'scripts'), { recursive: true })
    cpSync(join(root, SCRIPT), join(fixture, SCRIPT))
    writeFile(fixture, 'src/lib.rs', '')
    writeFile(fixture, 'migrations/20260806120000__ledger_checkpoints.sql', 'SELECT 1;\n')
    // The exact shape of the real incident: a second file claiming a version
    // that is already applied. sqlx keys on the numeric prefix, so this is not
    // a style problem — it takes the whole repo's test setup down.
    writeFile(fixture, 'migrations/20260806120000__policy_grant_narrowing.sql', 'SELECT 1;\n')
    const report = runDoctorExpectingFailure(fixture)
    assert.ok(report, 'doctor exited 0 on a duplicate migration version')
    const finding = report.findings.find((f) => f.check === 'duplicate-migration-version')
    assert.ok(finding, JSON.stringify(report.findings))
    assert.equal(finding.severity, 'fatal')
    assert.equal(finding.files.length, 2)
  } finally {
    rmSync(fixture, { recursive: true, force: true })
  }
})

test('a module declared without its file is fatal (incident 1: the crate stopped compiling)', () => {
  const fixture = mkdtempSync(join(tmpdir(), 'hsm-shared-tree-doctor-'))
  try {
    mkdirSync(join(fixture, 'scripts'), { recursive: true })
    cpSync(join(root, SCRIPT), join(fixture, SCRIPT))
    // `pub mod event_signatures;` landed before event_signatures.rs did.
    writeFile(fixture, 'src/lib.rs', 'pub mod event_signatures;\n')
    const report = runDoctorExpectingFailure(fixture)
    assert.ok(report, 'doctor exited 0 on a dangling module declaration')
    const finding = report.findings.find((f) => f.check === 'module-declared-without-file')
    assert.ok(finding, JSON.stringify(report.findings))
    assert.equal(finding.module, 'event_signatures')
  } finally {
    rmSync(fixture, { recursive: true, force: true })
  }
})

test('a module nested in an inline mod resolves through the inline directory, not beside the file', () => {
  // The false alarm that made the first version of this checker unusable: it
  // reported 26 fatals on a tree that compiled. `agent_runs.rs` declaring
  // `mod tests { mod foo; }` resolves to `agent_runs/tests/foo.rs`.
  withTree((fixture) => {
    writeFile(fixture, 'src/lib.rs', 'pub mod present;\npub mod outer;\n')
    writeFile(fixture, 'src/outer.rs', 'mod tests {\n    mod nested;\n}\n')
    writeFile(fixture, 'src/outer/tests/nested.rs', '// nested\n')
  }, (report) => {
    assert.equal(report.fatal, 0, `nested module misresolved: ${JSON.stringify(report.findings)}`)
  })
})

test('an unreachable file with dangling declarations is not reported', () => {
  // `src/investigation/mod.rs` genuinely dangles but nothing declares
  // `mod investigation`, so it never compiles and cannot break anyone.
  // Reporting it would train people to ignore this tool.
  withTree((fixture) => {
    writeFile(fixture, 'src/orphan/mod.rs', 'mod never_built;\n')
  }, (report) => {
    assert.equal(report.fatal, 0, `unreachable file reported: ${JSON.stringify(report.findings)}`)
  })
})

// ---------------------------------------------------------------------------
// CHECK 4 — a gating workflow absent from the default branch (bead hsm-i75c).
//
// These fixtures are real git repositories with a real `origin/main`, built
// without a network by writing the remote-tracking ref directly. A fixture that
// merely faked the ref would make the check vacuously pass, which is the failure
// mode this whole file exists to prevent.
// ---------------------------------------------------------------------------
function withGitTree(build, run, { publish = true } = {}) {
  const fixture = mkdtempSync(join(tmpdir(), 'hsm-shared-tree-doctor-git-'))
  const g = (...argv) => execFileSync('git', argv, { cwd: fixture, encoding: 'utf8' })
  try {
    mkdirSync(join(fixture, 'scripts'), { recursive: true })
    cpSync(join(root, SCRIPT), join(fixture, SCRIPT))
    writeFile(fixture, 'src/lib.rs', '')
    writeFile(fixture, 'migrations/20260101000000__base.sql', 'SELECT 1;\n')
    g('init', '--quiet', '--initial-branch=main')
    g('config', 'user.email', 't@example.com')
    g('config', 'user.name', 't')
    g('remote', 'add', 'origin', 'https://example.invalid/r.git')
    build(fixture, { publish: () => {
      g('add', '-A')
      g('commit', '--quiet', '-m', 'published')
      g('update-ref', 'refs/remotes/origin/main', g('rev-parse', 'HEAD').trim())
    } })
    if (publish) {
      // Anything created after the publish above stays off origin/main.
      try { g('rev-parse', '--verify', 'refs/remotes/origin/main') } catch {
        g('add', '-A')
        g('commit', '--quiet', '-m', 'base')
        g('update-ref', 'refs/remotes/origin/main', g('rev-parse', 'HEAD').trim())
      }
    }
    run(runDoctor(fixture))
  } finally {
    rmSync(fixture, { recursive: true, force: true })
  }
}

const GATING_WORKFLOW = 'name: Committed tree compiles\non:\n  push:\n    branches: [main, "feat/**"]\n'
const TAG_RELEASE_WORKFLOW = 'name: Release\non:\n  push:\n    tags:\n      - "hsm-agent-v*"\n  workflow_dispatch:\n'
const DISPATCH_ONLY_WORKFLOW = 'name: Manual\non:\n  workflow_dispatch:\n'

test('a branch-gating workflow absent from the default branch warns', () => {
  withGitTree((fixture, { publish }) => {
    publish()
    // Written AFTER the publish, so it exists on disk and not on origin/main.
    // It may run for an eligible feature push but does not yet gate main.
    writeFile(fixture, '.github/workflows/committed-tree-compiles.yml', GATING_WORKFLOW)
  }, (report) => {
    const finding = report.findings.find((f) => f.check === 'workflow-absent-from-default-branch')
    assert.ok(finding, JSON.stringify(report.findings))
    assert.equal(finding.severity, 'warn')
    assert.match(finding.file, /committed-tree-compiles\.yml$/)
    assert.equal(report.fatal, 0, 'must not block a branch that is legitimately adding a workflow')
  })
})

test('a gating workflow present on the default branch is not reported', () => {
  withGitTree((fixture, { publish }) => {
    writeFile(fixture, '.github/workflows/committed-tree-compiles.yml', GATING_WORKFLOW)
    publish()
  }, (report) => {
    assert.equal(
      report.findings.filter((f) => f.check === 'workflow-absent-from-default-branch').length,
      0,
      JSON.stringify(report.findings),
    )
  })
})

test('a workflow_dispatch-only lane absent from the default branch is not reported', () => {
  // It makes no claim to gate on repository events, so its absence is not a
  // silent non-enforcement. Crying wolf here is how a warn class gets ignored.
  withGitTree((fixture, { publish }) => {
    publish()
    writeFile(fixture, '.github/workflows/manual.yml', DISPATCH_ONLY_WORKFLOW)
  }, (report) => {
    assert.equal(
      report.findings.filter((f) => f.check === 'workflow-absent-from-default-branch').length,
      0,
      JSON.stringify(report.findings),
    )
  })
})

test('a tag-push release absent from the default branch is not reported', () => {
  // GitHub resolves push workflows from the pushed commit or tag, including
  // workflows not merged into the default branch. A tag-only release lane is
  // therefore runnable and must not inherit the branch-gate warning.
  withGitTree((fixture, { publish }) => {
    publish()
    writeFile(fixture, '.github/workflows/release.yml', TAG_RELEASE_WORKFLOW)
  }, (report) => {
    assert.equal(
      report.findings.filter((f) => f.check === 'workflow-absent-from-default-branch').length,
      0,
      JSON.stringify(report.findings),
    )
  })
})

test('a tree with no origin remote is not checked for workflow registration', () => {
  // Nothing to be absent from. The doctor runs in worktrees and fresh clones
  // that have no remote-tracking main; it must stay silent there.
  const fixture = mkdtempSync(join(tmpdir(), 'hsm-shared-tree-doctor-noremote-'))
  try {
    mkdirSync(join(fixture, 'scripts'), { recursive: true })
    cpSync(join(root, SCRIPT), join(fixture, SCRIPT))
    writeFile(fixture, 'src/lib.rs', '')
    writeFile(fixture, '.github/workflows/committed-tree-compiles.yml', GATING_WORKFLOW)
    const report = runDoctor(fixture)
    assert.equal(
      report.findings.filter((f) => f.check === 'workflow-absent-from-default-branch').length,
      0,
      JSON.stringify(report.findings),
    )
  } finally {
    rmSync(fixture, { recursive: true, force: true })
  }
})
