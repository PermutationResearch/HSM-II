import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { cpSync, mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import test from 'node:test'
import { dirname, join, resolve } from 'node:path'

const root = resolve(import.meta.dirname, '..')
const fixturePaths = [
  'scripts/company-os-mutation-auth-inventory.mjs',
  'config/company-os-mutation-auth-classifications.json',
  'crates/company-os-api/src/http.rs',
  'migrations',
  'src/console/mod.rs',
  'src/company_os',
]

test('test-only Rust route fixtures are excluded from the production mutation inventory', () => {
  const fixture = mkdtempSync(join(tmpdir(), 'hsm-mutation-auth-test-source-'))
  try {
    for (const path of fixturePaths) {
      const target = join(fixture, path)
      mkdirSync(dirname(target), { recursive: true })
      cpSync(join(root, path), target, { recursive: true })
    }
    writeFileSync(
      join(fixture, 'src/company_os/inventory_probe_tests.rs'),
      'fn fixture() { Router::new().route("/v1/chat/completions", post(move || async {})); }\n',
    )

    const result = spawnSync(
      process.execPath,
      ['scripts/company-os-mutation-auth-inventory.mjs', '--summary', '--check'],
      { cwd: fixture, encoding: 'utf8' },
    )
    assert.equal(result.status, 0, result.stderr || result.stdout)
    assert.doesNotMatch(result.stdout, /\/v1\/chat\/completions|\"handler\":\"move\"/)
  } finally {
    rmSync(fixture, { recursive: true, force: true })
  }
})
