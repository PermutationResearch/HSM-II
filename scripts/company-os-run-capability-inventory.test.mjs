import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import test from 'node:test'
import { resolve } from 'node:path'

const root = resolve(import.meta.dirname, '..')

test('run capability action routes retain their exact transport and transaction authority model', () => {
  const output = execFileSync(
    process.execPath,
    ['scripts/company-os-mutation-auth-inventory.mjs', '--summary'],
    { cwd: root, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 },
  )
  const inventory = JSON.parse(output)
  const relevant = inventory.classification_errors.filter((message) =>
    message.includes('transport bearer authentication')
      || message.includes('capability-actions/authorize')
      || message.includes('capability-actions/:action_id/settle'))
  assert.deepEqual(relevant, [])
})
