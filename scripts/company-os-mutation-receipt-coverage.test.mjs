#!/usr/bin/env node

import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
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

test('SQL receipt wrappers are followed transitively for Gate selection', () => {
  const result = run()
  const route = result.routes.find(
    (row) => row.path === '/api/company/companies/:company_id/run-forks/:fork_id/select',
  )
  assert.ok(route)
  assert.equal(route.carries_receipt, true)
  assert.match(route.receipt_via, /select_winner_authenticated_tx/)
})

test('transaction-owning helper wrappers keep the external wake receipt visible', () => {
  const result = run()
  const route = result.routes.find(
    (row) => row.path === '/api/company/companies/:company_id/external-adapter/wake',
  )
  assert.ok(route)
  assert.equal(route.carries_receipt, true)
  assert.match(route.receipt_via, /dispatch_external_wake_with_admission/)
})

test('generic transaction helper keeps papercut receipts visible', () => {
  const result = run()
  for (const path of [
    '/api/company/companies/:company_id/papercuts',
    '/api/company/companies/:company_id/papercuts/:papercut_id/resolve',
    '/api/company/companies/:company_id/papercuts/:papercut_id/promote-task',
  ]) {
    const route = result.routes.find((row) => row.path === path)
    assert.ok(route, `route missing from receipt inventory: ${path}`)
    assert.equal(route.carries_receipt, true)
    assert.match(route.receipt_via, /^post_(papercut|resolve_papercut|promote_papercut)/)
  }
})

test('worker admission receipts remain visible through nested request wrappers', () => {
  const result = run()
  const route = result.routes.find((row) => row.path === '/api/company/tasks/:task_id/execute-worker')
  assert.ok(route, 'worker route must stay in the governed inventory')
  assert.equal(route.carries_receipt, true)
  assert.match(route.receipt_via, /admitted_task_company_context_inner/)
})

test('non-atomic external routes are explicit and carry an authenticated intent receipt', () => {
  const baseline = JSON.parse(
    readFileSync(resolve(root, 'config/company-os-mutation-receipt-baseline.json'), 'utf8'),
  )
  assert.deepEqual(baseline.known_missing_receipt_routes_current, [])
  const external = baseline.known_non_atomic_receipt_routes_current
  assert.equal(external.length, 4)

  const result = run()
  for (const path of [
    '/api/company/companies/:company_id/dialogue/sessions/:session_id/fork',
    '/api/company/companies/:company_id/dialogue/sessions/:session_id/ingest',
    '/api/company/companies/:company_id/dialogue/sessions/:session_id/rewind',
    '/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames/:frame_id/successor/prepare',
  ]) {
    const route = result.routes.find((row) => row.path === path)
    assert.ok(route, `route missing from receipt inventory: ${path}`)
    assert.equal(route.carries_receipt, true)
    assert.match(route.receipt_via, /record_(dialogue_intent|successor_preparation_request)_tx/)
  }
})
