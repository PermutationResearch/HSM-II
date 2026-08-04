// node --test scripts/check-pinned-reads.test.mjs
//
// Proves the pinned-reads ratchet (bead hsm-invariant-grep-ratchets-sqeo,
// ratchet 1): a raw path-based read in a mediator module fails, clean and
// content-allowlisted shapes pass, and test code after `#[cfg(test)]` is out
// of scope.

import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { tmpdir } from 'node:os'

const REPO = resolve(import.meta.dirname, '..')
const SCRIPT = resolve(REPO, 'scripts/check-pinned-reads.sh')

function runOn(source) {
  const dir = mkdtempSync(join(tmpdir(), 'pinned-reads-'))
  const module = join(dir, 'fixture.rs')
  writeFileSync(module, source)
  try {
    const stdout = execFileSync('bash', [SCRIPT], {
      cwd: REPO,
      encoding: 'utf8',
      env: { ...process.env, HSM_PINNED_READ_MODULES: module },
    })
    return { code: 0, output: stdout }
  } catch (error) {
    return { code: error.status, output: `${error.stdout}${error.stderr}` }
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}

test('raw read in production code fails the gate', () => {
  const { code, output } = runOn(`
fn load(path: &std::path::Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}
`)
  assert.equal(code, 1)
  assert.match(output, /pinned-read violation/)
})

test('File::open in production code fails the gate', () => {
  const { code } = runOn(`
fn open(path: &std::path::Path) -> std::fs::File {
    std::fs::File::open(path).unwrap()
}
`)
  assert.equal(code, 1)
})

test('clean module passes', () => {
  const { code, output } = runOn(`
fn read(path: &std::path::Path) -> Option<Vec<u8>> {
    read_pinned_bounded_bytes(path, 65536, "control file").ok().flatten()
}
`)
  assert.equal(code, 0)
  assert.match(output, /OK: agent-writable-file mediators/)
})

test('content-allowlisted site passes', () => {
  const { code } = runOn(`
fn diff(child: &std::path::Path) {
    let file = std::fs::File::open(child)
        .map_err(|error| format!("VCS broker clone diff file failed: {error}"))
        .unwrap();
    drop(file);
}
`)
  assert.equal(code, 0)
})

test('raw reads after #[cfg(test)] are out of scope', () => {
  const { code } = runOn(`
fn production() {}
#[cfg(test)]
mod tests {
    fn fixture(path: &std::path::Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }
}
`)
  assert.equal(code, 0)
})
