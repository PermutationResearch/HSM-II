import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import test from 'node:test'
import { measure } from './architecture-sync.mjs'

const root = resolve(import.meta.dirname, '..')
const script = join(root, 'scripts/architecture-sync.mjs')

test('every source in the Company OS map has exactly one owner', () => {
  const config = JSON.parse(readFileSync(join(root, 'architecture.config.json'), 'utf8'))
  const result = measure(root, config)
  assert.deepEqual(result.ambiguous, [], 'source ownership must be unambiguous')
  assert.deepEqual(result.unclaimed, [], 'new source files need a reviewed map owner')
})

test('check rejects unowned source even after regenerating the map', () => {
  const fixture = mkdtempSync(join(tmpdir(), 'company-os-architecture-'))
  try {
    writeFileSync(join(fixture, 'architecture.config.json'), JSON.stringify({
      coverage: 'coverage.json', output: 'measured.ts', sources: ['*.rs'], ignore: [],
    }))
    writeFileSync(join(fixture, 'coverage.json'), '{}')
    writeFileSync(join(fixture, 'unowned.rs'), 'pub struct NewSubsystem;\n')
    const options = { cwd: fixture, env: { ...process.env, ARCH_ROOT: `${fixture}/` }, encoding: 'utf8' }
    execFileSync(process.execPath, [script], options)
    const result = spawnSync(process.execPath, [script, '--check'], options)
    assert.equal(result.status, 1, 'regeneration must not turn missing ownership green')
    assert.match(result.stdout + result.stderr, /unowned\.rs/)
  } finally {
    rmSync(fixture, { recursive: true, force: true })
  }
})

test('scope exclusions can omit documented out-of-scope source families', () => {
  const fixture = mkdtempSync(join(tmpdir(), 'company-os-architecture-scope-'))
  try {
    writeFileSync(join(fixture, 'coverage.json'), '{}')
    writeFileSync(join(fixture, 'unowned.rs'), 'pub struct InScope;\n')
    mkdirSync(join(fixture, 'excluded', 'nested'), { recursive: true })
    writeFileSync(join(fixture, 'excluded', 'benchmark.rs'), 'pub struct OutOfScope;\n')
    writeFileSync(join(fixture, 'excluded', 'nested', 'support.rs'), 'pub struct AlsoOutOfScope;\n')
    const result = measure(fixture, {
      coverage: 'coverage.json',
      output: 'measured.ts',
      sources: ['**/*.rs'],
      ignore: ['excluded/**/*.rs'],
    })
    assert.deepEqual(result.unclaimed, ['unowned.rs'])
  } finally {
    rmSync(fixture, { recursive: true, force: true })
  }
})
