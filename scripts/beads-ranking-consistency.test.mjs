#!/usr/bin/env node

import assert from 'node:assert/strict'
import test from 'node:test'

import { evaluateRankingConsistency } from './verify-beads-ranking-consistency.mjs'

const doctorFindings = [
  { id: 'dep.dead_closed_blocking_edges', message: '1 open issue(s): task-a' },
  { id: 'dep.fully_unblocked_open', message: '1 open issue(s): task-a' },
]

function fixture({
  targetStatus = 'closed',
  targetPresent = true,
  ready = ['task-a'],
  blocked = [],
  findings = doctorFindings,
} = {}) {
  const issues = [{ id: 'task-a', status: 'open' }]
  if (targetPresent) issues.push({ id: 'task-prerequisite', status: targetStatus })
  const dependency = { issue_id: 'task-a', depends_on_id: 'task-prerequisite', type: 'blocks' }
  const dependenciesByIssue = new Map([['task-a', [dependency]]])
  if (targetPresent && targetStatus !== 'closed') dependenciesByIssue.set('task-prerequisite', [dependency])
  return {
    issues,
    dependenciesByIssue,
    readyIds: new Set(ready),
    blockedIds: new Set(blocked),
    robotPlanIds: new Set(targetStatus === 'closed' ? ['task-a'] : ['task-a', 'task-prerequisite']),
    doctorFindings: findings,
  }
}

test('closed blocking edges are historical prerequisites when ranking agrees', () => {
  const report = evaluateRankingConsistency(fixture())
  assert.equal(report.ok, true)
  assert.equal(report.doctor.informational_findings.length, 2)
  assert.equal(report.doctor.retained_target_findings.length, 0)
  assert.deepEqual(report.errors, [])
})

test('tombstoned issues are terminal and excluded from active ranking checks', () => {
  const report = evaluateRankingConsistency({
    issues: [{ id: 'retired', status: 'tombstone', issue_type: 'task' }],
    dependenciesByIssue: new Map(),
    readyIds: new Set(),
    blockedIds: new Set(),
    robotPlanIds: new Set(),
  })

  assert.equal(report.ok, true)
  assert.deepEqual(report.errors, [])
})

test('a missing dependency target retains the doctor finding and fails closed', () => {
  const report = evaluateRankingConsistency(fixture({ targetPresent: false }))
  assert.equal(report.ok, false)
  assert.equal(report.doctor.retained_target_findings.length, 2)
  assert.equal(report.errors[0].code, 'dependency_target_missing')
})

test('ready and blocked output must agree with an active dependency', () => {
  const report = evaluateRankingConsistency(fixture({
    targetStatus: 'open',
    ready: ['task-a', 'task-prerequisite'],
  }))
  assert.equal(report.ok, false)
  assert.equal(report.doctor.retained_target_findings.length, 2)
  assert.ok(report.errors.some((error) => error.code === 'active_blocker_not_blocked'))
  assert.ok(report.errors.some((error) => error.code === 'blocked_marked_ready'))
})

test('an active dependency is consistent when br blocked reports it', () => {
  const report = evaluateRankingConsistency(fixture({
    targetStatus: 'open',
    ready: ['task-prerequisite'],
    blocked: ['task-a'],
    findings: [],
  }))
  assert.equal(report.ok, true)
})

test('unfinished children block an epic without blocking an otherwise ready child', () => {
  const parentChild = { issue_id: 'child', depends_on_id: 'epic', type: 'parent-child' }
  const report = evaluateRankingConsistency({
    issues: [
      { id: 'epic', status: 'open', issue_type: 'epic' },
      { id: 'child', status: 'open', issue_type: 'task' },
    ],
    dependenciesByIssue: new Map([['epic', [parentChild]], ['child', [parentChild]]]),
    readyIds: new Set(['child']),
    blockedIds: new Set(['epic']),
    robotPlanIds: new Set(['epic', 'child']),
  })
  assert.equal(report.ok, true)
})

test('a child inherits an upstream blocker from its parent', () => {
  const parentChild = { issue_id: 'child', depends_on_id: 'parent', type: 'parent-child' }
  const parentBlocker = { issue_id: 'parent', depends_on_id: 'gate', type: 'blocks' }
  const report = evaluateRankingConsistency({
    issues: [
      { id: 'parent', status: 'open', issue_type: 'feature' },
      { id: 'child', status: 'open', issue_type: 'task' },
      { id: 'gate', status: 'open', issue_type: 'task' },
    ],
    dependenciesByIssue: new Map([
      ['parent', [parentChild, parentBlocker]],
      ['child', [parentChild]],
      ['gate', [parentBlocker]],
    ]),
    readyIds: new Set(['gate']),
    blockedIds: new Set(['parent', 'child']),
    robotPlanIds: new Set(['gate']),
  })
  assert.equal(report.ok, true)
})

test('shared parent readiness is memoized once per ranking snapshot', () => {
  const childOne = { issue_id: 'child-one', depends_on_id: 'parent', type: 'parent-child' }
  const childTwo = { issue_id: 'child-two', depends_on_id: 'parent', type: 'parent-child' }
  const parentBlocker = { issue_id: 'parent', depends_on_id: 'gate', type: 'blocks' }
  const report = evaluateRankingConsistency({
    issues: [
      { id: 'parent', status: 'open', issue_type: 'feature' },
      { id: 'child-one', status: 'open', issue_type: 'task' },
      { id: 'child-two', status: 'open', issue_type: 'task' },
      { id: 'gate', status: 'open', issue_type: 'task' },
    ],
    dependenciesByIssue: new Map([
      ['parent', [childOne, childTwo, parentBlocker]],
      ['child-one', [childOne]],
      ['child-two', [childTwo]],
      ['gate', [parentBlocker]],
    ]),
    readyIds: new Set(['gate']),
    blockedIds: new Set(['parent', 'child-one', 'child-two']),
    robotPlanIds: new Set(['gate']),
  })

  assert.equal(report.ok, true)
  assert.equal(report.dependency_dag.upstream_evaluations, 1)
})

test('cyclic parent relationships fail the ranking consistency check', () => {
  const firstParent = { issue_id: 'first', depends_on_id: 'second', type: 'parent-child' }
  const secondParent = { issue_id: 'second', depends_on_id: 'first', type: 'parent-child' }
  const report = evaluateRankingConsistency({
    issues: [
      { id: 'first', status: 'open', issue_type: 'task' },
      { id: 'second', status: 'open', issue_type: 'task' },
    ],
    dependenciesByIssue: new Map([
      ['first', [firstParent, secondParent]],
      ['second', [firstParent, secondParent]],
    ]),
    readyIds: new Set(),
    blockedIds: new Set(['first', 'second']),
    robotPlanIds: new Set(),
  })

  assert.equal(report.ok, false)
  assert.ok(report.errors.some((error) => error.code === 'dependency_cycle'))
})
