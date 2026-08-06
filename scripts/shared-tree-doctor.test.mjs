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
