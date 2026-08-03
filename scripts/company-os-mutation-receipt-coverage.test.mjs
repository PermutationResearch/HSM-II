#!/usr/bin/env node

import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import test from 'node:test'
import { resolve } from 'node:path'

const root = resolve(import.meta.dirname, '..')
const script = resolve(root, 'scripts/company-os-mutation-receipt-coverage.mjs')

function run(...args) {
  return JSON.parse(
    execFileSync('node', [script, ...args], {
      cwd: root,
      encoding: 'utf8',
      maxBuffer: 64 * 1024 * 1024,
    }),
  )
}

test('call-chain discovery never resolves Rust method calls as free functions', () => {
  const result = run('--self-test')
  assert.equal(result.ok, true)
  assert.deepEqual(result.calls, ['rollback', 'record_governed_receipt_tx'])
})

test('the checked receipt baseline matches the current route inventory', () => {
  const result = run('--check', '--summary')
  assert.equal(result.summary.ratchet_errors, 0)
  assert.equal(
    result.summary.handler_owned_routes,
    result.summary.handler_owned_routes_baseline,
  )
  assert.equal(result.summary.carries_receipt, result.summary.receipt_writer_baseline)
  assert.equal(result.summary.missing_receipt, result.summary.missing_receipt_baseline)
})
