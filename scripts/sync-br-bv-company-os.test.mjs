import assert from 'node:assert/strict'
import test from 'node:test'

import {
  acquireSyncProcessLock,
  beadsEpochSourceRevision,
  canonicalGateSummary,
  canonicalBeadsGateRows,
  canonicalBeadsSnapshotDigest,
  planFullSnapshotProjection,
  projectionCapabilityRefs,
  projectionSyncLockPath,
  readStableBeadsEpoch,
  requireZeroDeferredProjectionDrift,
  runBoundedPeriodic,
  worldRepairReference,
} from './sync-br-bv-company-os.mjs'
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { resolve } from 'node:path'

const correlation = {
  bead_id: 'bead-1',
  task_id: 'task-1',
  phase: 'linked',
  provenance: 'canonical_br_bv_opener',
}

test('only explicitly labelled Beads opt into unattended Company OS execution', () => {
  const ordinary = projectionCapabilityRefs({ id: 'hsm-ordinary', labels: ['backend'] })
  const unattended = projectionCapabilityRefs({ id: 'hsm-proof', labels: ['company-os-auto'] })
  assert.equal(ordinary.some((entry) => entry.kind === 'mode' && entry.ref === 'unattended'), false)
  assert.equal(unattended.some((entry) => entry.kind === 'mode' && entry.ref === 'unattended'), true)
  assert.equal(unattended.some((entry) => entry.kind === 'ticket' && entry.ref === 'hsm-proof'), true)
})

test('projection evidence exposes the canonical claim-eligibility gate fields', () => {
  assert.deepEqual(canonicalGateSummary([]), {
    status: 'not_recorded',
    all_required_passed: true,
    critical: 0,
    passed: 0,
    failed: 0,
    total: 0,
  })
  assert.deepEqual(canonicalGateSummary([{ passed: true }, { passed: false }]), {
    status: 'failing',
    all_required_passed: false,
    critical: 1,
    passed: 1,
    failed: 1,
    total: 2,
  })
})

test('projection script anchors runtime paths to its repository, not the caller cwd', () => {
  const source = readFileSync(resolve(import.meta.dirname, 'sync-br-bv-company-os.mjs'), 'utf8')
  assert.match(source, /resolve\(dirname\(fileURLToPath\(import\.meta\.url\)\), '\.\.'\)/)
  assert.doesNotMatch(source, /const root = process\.cwd\(\)/)
  assert.match(source, /process\.env\.HSM_BR_BV_BINDING_FILE/)
  assert.match(source, /source_revision: sourceRevision,/)
  assert.doesNotMatch(source, /source_revision: `\$\{sourceRevision\};bead:/)
})

test('projection requests reuse the private local API bearer', () => {
  const source = readFileSync(resolve(import.meta.dirname, 'sync-br-bv-company-os.mjs'), 'utf8')
  assert.match(source, /process\.env\.HSM_COMPANY_API_BEARER_FILE/)
  assert.match(source, /resolve\(authHome, 'company-os-api\.bearer'\)/)
  assert.match(source, /process\.env\.HSM_COMPANY_API_BEARER_TOKEN/)
  assert.match(source, /headers\.authorization = `Bearer \$\{transportBearer\}`/)
})

test('projection lock follows the selected binding without changing the canonical default', () => {
  const canonical = resolve('/repo', '.env.br-bv.local')
  const isolated = resolve('/private/tmp', 'five-loop-binding.env')
  assert.equal(projectionSyncLockPath(canonical), `${canonical}.sync.lock`)
  assert.equal(projectionSyncLockPath(isolated), `${isolated}.sync.lock`)
  assert.notEqual(projectionSyncLockPath(canonical), projectionSyncLockPath(isolated))
})

function input(overrides = {}) {
  return {
    snapshot: {
      scope: 'all',
      complete: true,
      issues: [{ id: 'bead-1', status: 'closed', updated_at: '2026-07-30T12:00:00Z' }],
    },
    readyIds: new Set(),
    correlations: [correlation],
    tasks: [{ id: 'task-1', state: 'open' }],
    runs: [],
    sourceRevision: 'git:0123456789abcdef0123456789abcdef01234567',
    ...overrides,
  }
}

test('full snapshot planning maps closed Beads to cancelled with exact source revision', () => {
  const plan = planFullSnapshotProjection(input())

  assert.deepEqual(plan.updates, [{
    beadId: 'bead-1',
    taskId: 'task-1',
    fromState: 'open',
    toState: 'cancelled',
    sourceRevision: 'git:0123456789abcdef0123456789abcdef01234567;bead:2026-07-30T12:00:00Z',
    reason: 'canonical full-snapshot projection at git:0123456789abcdef0123456789abcdef01234567;bead:2026-07-30T12:00:00Z',
  }])
})

test('canonical closed Bead preserves a task completed by the governed close saga', () => {
  const plan = planFullSnapshotProjection(input({
    tasks: [{ id: 'task-1', state: 'done' }],
  }))
  assert.deepEqual(plan.updates, [])
  assert.equal(plan.observations[0].desiredExecutionState, 'done')
  assert.equal(plan.observations[0].canonicalStatus, 'closed')
})

test('projection fails closed when the snapshot is unavailable or not explicitly complete', () => {
  assert.throws(
    () => planFullSnapshotProjection(input({ snapshot: null })),
    /full Beads snapshot is unavailable/,
  )
  assert.throws(
    () => planFullSnapshotProjection(input({
      snapshot: { scope: 'ready', complete: true, issues: [] },
    })),
    /scope=all/,
  )
  assert.throws(
    () => planFullSnapshotProjection(input({
      snapshot: { scope: 'all', complete: false, issues: [] },
    })),
    /explicitly complete/,
  )
  assert.throws(
    () => planFullSnapshotProjection(input({
      snapshot: { scope: 'all', complete: true, issues: [] },
    })),
    /missing linked issue bead-1/,
  )
})

test('tombstoned canonical Beads retire advisory projections', () => {
  const plan = planFullSnapshotProjection(input({
    snapshot: {
      scope: 'all',
      complete: true,
      issues: [{ id: 'bead-1', status: 'tombstone', updated_at: '2026-07-30T12:00:00Z' }],
    },
  }))
  assert.equal(plan.updates[0]?.toState, 'cancelled')
})

test('projection defers canonical hsm and legacy hsm_auto runs plus close_pending settlement', () => {
  for (const externalSystem of ['hsm', 'hsm_auto']) {
    const active = planFullSnapshotProjection(input({
      runs: [{
        id: `run-${externalSystem}`,
        task_id: 'task-1',
        status: 'running',
        external_system: externalSystem,
      }],
    }))
    assert.equal(active.updates.length, 0)
    assert.deepEqual(active.deferred, [{
      beadId: 'bead-1',
      taskId: 'task-1',
      reason: 'active_authoritative_run',
      runId: `run-${externalSystem}`,
      externalSystem,
    }])
  }

  const settling = planFullSnapshotProjection(input({
    tasks: [{ id: 'task-1', state: 'close_pending' }],
  }))
  assert.equal(settling.updates.length, 0)
  assert.deepEqual(settling.deferred, [{
    beadId: 'bead-1',
    taskId: 'task-1',
    reason: 'close_pending',
  }])
})

test('deferred projection drift fails reconciliation instead of permitting success health', () => {
  assert.throws(
    () => requireZeroDeferredProjectionDrift({
      deferred: [
        { reason: 'active_authoritative_run' },
        { reason: 'close_pending' },
        { reason: 'active_authoritative_run' },
      ],
    }),
    (error) => {
      assert.equal(error.name, 'ProjectionDriftError')
      assert.deepEqual(error.projectionSummary, {
        unresolvedProjectionDrift: 3,
        deferredReasons: { active_authoritative_run: 2, close_pending: 1 },
      })
      return true
    },
  )
  assert.doesNotThrow(() => requireZeroDeferredProjectionDrift({ deferred: [] }))
})

test('canonical snapshot digest is order and object-key stable but content-sensitive', () => {
  const left = [
    { id: 'bead-2', status: 'open', nested: { z: 2, a: 1 } },
    { id: 'bead-1', status: 'closed' },
  ]
  const reordered = [
    { status: 'closed', id: 'bead-1' },
    { nested: { a: 1, z: 2 }, status: 'open', id: 'bead-2' },
  ]
  assert.equal(canonicalBeadsSnapshotDigest(left), canonicalBeadsSnapshotDigest(reordered))
  assert.notEqual(
    canonicalBeadsSnapshotDigest(left),
    canonicalBeadsSnapshotDigest([{ ...left[0], status: 'closed' }, left[1]]),
  )
})

test('stable Beads epoch retries mixed readiness and gates then returns one persisted epoch digest', async () => {
  let observation = 0
  const versions = ['v1', 'v2', 'v2', 'v2']
  const epoch = await readStableBeadsEpoch({
    maxAttempts: 2,
    readFullSnapshot: () => {
      const version = versions[observation]
      observation += 1
      return [{ id: 'bead-1', status: version === 'v1' ? 'open' : 'closed', updated_at: version }]
    },
    readReadyIssues: () => {
      const version = versions[Math.max(0, observation - 1)]
      return version === 'v1' ? [{ id: 'bead-1' }] : []
    },
    readPriorities: () => [{ issue_id: 'bead-1', score: 1 }],
    readGates: (issue) => [{ passed: issue.status === 'closed', status: issue.status }],
  })

  assert.equal(observation, 4)
  assert.equal(epoch.attempts, 2)
  assert.equal(epoch.snapshot.issues[0].status, 'closed')
  assert.deepEqual(epoch.readyIssues, [])
  assert.deepEqual(epoch.gatesByIssue['bead-1'], [{ passed: true, status: 'closed' }])
  assert.match(epoch.snapshotDigest, /^[0-9a-f]{64}$/)
  assert.match(epoch.epochDigest, /^[0-9a-f]{64}$/)
  assert.equal(
    beadsEpochSourceRevision(epoch.snapshotDigest, epoch.epochDigest),
    `beads-snapshot-sha256:${epoch.snapshotDigest};epoch-sha256:${epoch.epochDigest}`,
  )
})

test('proof-scoped epoch excludes every issue, readiness row, priority, and gate outside its unique label', async () => {
  const gateReads = []
  const scoped = await readStableBeadsEpoch({
    projectionScopeLabel: 'mcp-five-loop-proof-scope-abc123',
    readFullSnapshot: async () => ({ issues: [
      { id: 'proof-bead', labels: ['company-os-auto', 'mcp-five-loop-proof-scope-abc123'] },
      { id: 'unrelated-bead', labels: ['company-os-auto'] },
    ] }),
    readReadyIssues: async () => ({ issues: [
      { id: 'proof-bead' },
      { id: 'unrelated-bead' },
    ] }),
    readPriorities: async () => ({ items: [
      { issue_id: 'proof-bead', score: 10 },
      { issue_id: 'unrelated-bead', score: 99 },
    ] }),
    readGates: async (issue) => {
      gateReads.push(issue.id)
      return { results: [{ passed: issue.id === 'proof-bead' }] }
    },
  })

  assert.deepEqual(scoped.snapshot.issues.map((issue) => issue.id), ['proof-bead'])
  assert.deepEqual(scoped.readyIssues.map((issue) => issue.id), ['proof-bead'])
  assert.deepEqual(scoped.priorities.map((entry) => entry.issue_id), ['proof-bead'])
  assert.deepEqual(Object.keys(scoped.gatesByIssue), ['proof-bead'])
  assert.deepEqual([...new Set(gateReads)], ['proof-bead'])
})

test('stable Beads epoch fails closed when every observation changes', async () => {
  let revision = 0
  await assert.rejects(
    readStableBeadsEpoch({
      maxAttempts: 2,
      readFullSnapshot: () => [{ id: 'bead-1', updated_at: String(revision += 1) }],
      readReadyIssues: () => [],
      readPriorities: () => [],
      readGates: () => [],
    }),
    /changed during 2 observation attempts/,
  )
})

test('stable Beads epoch removes non-semantic bv float jitter but preserves material priority changes', async () => {
  let jitterRead = 0
  const stable = await readStableBeadsEpoch({
    maxAttempts: 1,
    readFullSnapshot: () => [{ id: 'bead-1', status: 'open' }],
    readReadyIssues: () => [{ id: 'bead-1' }],
    readPriorities: () => [{
      issue_id: 'bead-1',
      impact_score: jitterRead++ % 2 === 0 ? 0.3405139897186444 : 0.3405139938280415,
      explanation: {
        status: { computed_at: jitterRead % 2 === 0 ? '2026-07-30T21:18:28Z' : '2026-07-30T21:18:29Z' },
        top_reasons: [{ weight: jitterRead % 2 === 0 ? 0.0422783831 : 0.0422783877 }],
      },
    }],
    readGates: () => [],
  })
  assert.equal(stable.attempts, 1)
  assert.equal(stable.priorities[0].impact_score, 0.34051)
  assert.equal(stable.priorities[0].explanation.top_reasons[0].weight, 0.04228)
  assert.deepEqual(stable.priorities[0].explanation.status, {})

  let materialRead = 0
  await assert.rejects(
    readStableBeadsEpoch({
      maxAttempts: 2,
      readFullSnapshot: () => [{ id: 'bead-1', status: 'open' }],
      readReadyIssues: () => [{ id: 'bead-1' }],
      readPriorities: () => [{
        issue_id: 'bead-1',
        impact_score: materialRead++ % 2 === 0 ? 0.340514 : 0.350514,
      }],
      readGates: () => [],
    }),
    /changed during 2 observation attempts/,
  )
})

test('projection is an idempotent no-op when task state already matches', () => {
  const plan = planFullSnapshotProjection(input({
    tasks: [{ id: 'task-1', state: 'cancelled' }],
  }))

  assert.deepEqual(plan.updates, [])
  assert.deepEqual(plan.deferred, [])
})

test('a governed in-progress Bead keeps its single execution projection runnable', () => {
  const snapshot = {
    scope: 'all',
    complete: true,
    issues: [{ id: 'bead-1', status: 'in_progress', updated_at: '2026-07-30T12:00:00Z' }],
  }
  const reopen = planFullSnapshotProjection(input({
    snapshot,
    tasks: [{ id: 'task-1', state: 'blocked' }],
  }))
  assert.deepEqual(reopen.updates.map((entry) => [entry.fromState, entry.toState]), [
    ['blocked', 'open'],
  ])

  const running = planFullSnapshotProjection(input({
    snapshot,
    tasks: [{ id: 'task-1', state: 'in_progress' }],
  }))
  assert.deepEqual(running.updates, [])
  assert.equal(running.observations[0].desiredExecutionState, 'in_progress')
})

test('projection preserves every linked task for one Bead and its exact canonical status', () => {
  const plan = planFullSnapshotProjection(input({
    snapshot: {
      scope: 'all',
      complete: true,
      issues: [{ id: 'bead-1', status: 'in_progress', updated_at: '2026-07-30T12:00:00Z' }],
    },
    correlations: [
      correlation,
      { ...correlation, task_id: 'task-2' },
    ],
    tasks: [
      { id: 'task-1', state: 'open' },
      { id: 'task-2', state: 'cancelled' },
    ],
  }))

  assert.equal(plan.observations.length, 2)
  assert.deepEqual(
    plan.observations.map((entry) => [entry.taskId, entry.canonicalStatus]),
    [['task-1', 'in_progress'], ['task-2', 'in_progress']],
  )
  assert.deepEqual(
    plan.updates.map((entry) => [entry.taskId, entry.toState]),
    [['task-1', 'blocked'], ['task-2', 'blocked']],
  )
})

test('bounded periodic execution never overlaps ticks in one process', async () => {
  let active = 0
  let peak = 0
  let calls = 0
  const sleeps = []

  const results = await runBoundedPeriodic({
    iterations: 3,
    intervalMs: 5,
    sleep: async (milliseconds) => { sleeps.push(milliseconds) },
    runOnce: async () => {
      calls += 1
      active += 1
      peak = Math.max(peak, active)
      await Promise.resolve()
      active -= 1
      return calls
    },
  })

  assert.deepEqual(results, [1, 2, 3])
  assert.equal(peak, 1)
  assert.deepEqual(sleeps, [5, 5])
})

test('bounded periodic execution rejects unbounded or invalid configuration', async () => {
  await assert.rejects(
    runBoundedPeriodic({ iterations: Infinity, intervalMs: 1, runOnce: async () => {} }),
    /finite positive integer/,
  )
  await assert.rejects(
    runBoundedPeriodic({ iterations: 1, intervalMs: 0, runOnce: async () => {} }),
    /positive integer/,
  )
})

test('bounded periodic execution fails closed and stops after a failed tick', async () => {
  let calls = 0
  await assert.rejects(
    runBoundedPeriodic({
      iterations: 3,
      intervalMs: 1,
      sleep: async () => {},
      runOnce: async () => {
        calls += 1
        throw new Error('snapshot unavailable')
      },
    }),
    /snapshot unavailable/,
  )
  assert.equal(calls, 1)
})

test('supervised periodic execution retries failed-closed ticks without overlap', async () => {
  let calls = 0
  const errors = []
  const results = await runBoundedPeriodic({
    iterations: 2,
    intervalMs: 1,
    sleep: async () => {},
    continueOnError: true,
    onError: (error) => errors.push(error.message),
    runOnce: async () => {
      calls += 1
      if (calls === 1) throw new Error('Beads unavailable')
      return 'recovered'
    },
  })
  assert.deepEqual(results, [null, 'recovered'])
  assert.deepEqual(errors, ['Beads unavailable'])
})

test('cross-process lock refuses live owners and recovers stale owners', () => {
  const fixture = mkdtempSync(resolve(tmpdir(), 'hsm-beads-sync-lock-'))
  const lockPath = resolve(fixture, 'sync.lock')
  const release = acquireSyncProcessLock(lockPath, { pid: 41, isProcessAlive: () => true })
  assert.throws(
    () => acquireSyncProcessLock(lockPath, { pid: 42, isProcessAlive: () => true }),
    /another Beads projection sync owns/,
  )
  release()
  assert.equal(existsSync(lockPath), false)

  writeFileSync(lockPath, '99\n', { mode: 0o600 })
  const releaseRecovered = acquireSyncProcessLock(lockPath, {
    pid: 43,
    isProcessAlive: () => false,
  })
  releaseRecovered()
  assert.equal(existsSync(lockPath), false)
})

 test('world repair references stay tenant-bound and advertise narrow world capabilities', () => {
  const company = '11111111-1111-4111-8111-111111111111'
  const episode = '22222222-2222-4222-8222-222222222222'
  const issue = { id: 'repair-1', external_ref: `companyos-world-repair:${company}:${episode}`, labels: ['world-repair'] }
  assert.deepEqual(worldRepairReference(issue, company), { companyId: company, episodeId: episode })
  assert.throws(() => worldRepairReference(issue, episode), /cross-company/)
  const refs = projectionCapabilityRefs(issue)
  assert.ok(refs.some((r) => r.ref === 'company_world_repair'))
  assert.ok(!refs.some((r) => r.ref === 'hsm-ii-engineering' || r.ref === 'unattended'))
})

test('current br closure requirements remain visible without blocking repair claim', () => {
  const rows = canonicalBeadsGateRows({ current_status: 'open', history: [], legacy_results: [], gated_transitions: [
    { from: 'open', to: 'closed', gates: [{ gate: 'world_regression_verified', satisfied: false }] },
    { from: 'open', to: 'in_progress', gates: [{ gate: 'claim_ready', satisfied: true }] },
  ] })
  const summary = canonicalGateSummary(rows)
  assert.equal(summary.all_required_passed, true)
  assert.equal(summary.closure.all_required_passed, false)
  assert.equal(canonicalGateSummary(canonicalBeadsGateRows({ current_status: 'open', history: [], legacy_results: [], gated_transitions: [{ from: 'open', to: 'in_progress', gates: [{ gate: 'claim_ready', satisfied: false }] }] })).all_required_passed, false)
})
