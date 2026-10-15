#!/usr/bin/env node

import { execFileSync } from 'node:child_process'
import { createHash, randomUUID } from 'node:crypto'
import {
  chmodSync,
  closeSync,
  constants,
  existsSync,
  fstatSync,
  fsyncSync,
  lstatSync,
  openSync,
  readFileSync,
  renameSync,
  unlinkSync,
  writeFileSync,
} from 'node:fs'
import { dirname, isAbsolute, resolve } from 'node:path'
import { homedir } from 'node:os'
import { fileURLToPath } from 'node:url'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
// Isolated proof runtimes may bind a tenant workspace outside this checkout.
// Keep Beads/git commands rooted at the repository while making the expected
// Company OS workspace explicit and tenant-scoped.
const workspaceRoot = resolve(process.env.HSM_COMPANY_OS_WORKSPACE_ROOT || root)
const bindingPath = resolve(process.env.HSM_BR_BV_BINDING_FILE || resolve(root, '.env.br-bv.local'))
const base = (process.env.HSM_CONSOLE_URL || 'http://127.0.0.1:3847').replace(/\/$/, '')
const brBase = ['--no-auto-flush', '--no-auto-import']
let activeReconciliationId = null

function runJson(command, args) {
  return JSON.parse(execFileSync(command, args, {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
  }))
}

function rows(value) {
  return Array.isArray(value) ? value : value?.issues ?? value?.items ?? value?.tasks ?? []
}

function canonicalJson(value) {
  if (value === null || typeof value === 'string' || typeof value === 'boolean') {
    return JSON.stringify(value)
  }
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) throw new Error('canonical Beads evidence contains a non-finite number')
    return JSON.stringify(value)
  }
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(',')}]`
  if (value && typeof value === 'object') {
    const entries = Object.entries(value)
      .filter(([, nested]) => nested !== undefined)
      .sort(([left], [right]) => left.localeCompare(right))
    return `{${entries.map(([key, nested]) => `${JSON.stringify(key)}:${canonicalJson(nested)}`).join(',')}}`
  }
  throw new Error(`unsupported canonical Beads evidence type: ${typeof value}`)
}

function sha256Canonical(value) {
  return createHash('sha256').update(canonicalJson(value)).digest('hex')
}

function sortCanonicalRows(inputRows) {
  return [...inputRows].sort((left, right) => canonicalJson(left).localeCompare(canonicalJson(right)))
}

const BEADS_PRIORITY_DECIMAL_PLACES = 5

function normalizeBeadsPriorityAnalytics(value) {
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) throw new Error('Beads priority analytics contain a non-finite number')
    return Number(value.toFixed(BEADS_PRIORITY_DECIMAL_PLACES))
  }
  if (Array.isArray(value)) return value.map(normalizeBeadsPriorityAnalytics)
  if (value && typeof value === 'object') {
    return Object.fromEntries(
      Object.entries(value)
        .filter(([key]) => key !== 'computed_at')
        .map(([key, nested]) => [key, normalizeBeadsPriorityAnalytics(nested)]),
    )
  }
  return value
}

export function canonicalBeadsSnapshotDigest(issues) {
  if (!Array.isArray(issues)) throw new Error('canonical Beads issues must be an array')
  return sha256Canonical(sortCanonicalRows(issues))
}

export function beadsEpochSourceRevision(snapshotDigest, epochDigest) {
  for (const [name, digest] of Object.entries({ snapshotDigest, epochDigest })) {
    if (!/^[0-9a-f]{64}$/.test(digest ?? '')) throw new Error(`${name} must be a SHA-256 digest`)
  }
  return `beads-snapshot-sha256:${snapshotDigest};epoch-sha256:${epochDigest}`
}

export async function readStableBeadsEpoch({
  readFullSnapshot,
  readReadyIssues,
  readPriorities,
  readGates,
  projectionScopeLabel = null,
  maxAttempts = 3,
}) {
  for (const reader of [readFullSnapshot, readReadyIssues, readPriorities, readGates]) {
    if (typeof reader !== 'function') throw new Error('stable Beads epoch requires every reader')
  }
  if (!Number.isSafeInteger(maxAttempts) || maxAttempts <= 0) {
    throw new Error('stable Beads epoch maxAttempts must be a positive integer')
  }
  if (projectionScopeLabel !== null && (
    typeof projectionScopeLabel !== 'string'
    || !/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(projectionScopeLabel)
  )) {
    throw new Error('projectionScopeLabel must be a bounded exact Beads label')
  }

  const observe = async () => {
    const allIssues = rows(await readFullSnapshot())
    const issues = projectionScopeLabel === null
      ? allIssues
      : allIssues.filter((issue) => Array.isArray(issue?.labels) && issue.labels.includes(projectionScopeLabel))
    const scopedIssueIds = new Set(issues.map((issue) => issue.id))
    const readyIssues = rows(await readReadyIssues())
      .filter((issue) => projectionScopeLabel === null || scopedIssueIds.has(issue.id))
    // `bv --robot-priority` performs parallel floating-point graph analytics.
    // Its semantically identical runs can differ in the eighth decimal place,
    // and embeds a fresh `computed_at` timestamp in every recommendation.
    // Neither may make a stable Beads epoch impossible. Preserve five
    // decimal places for projection evidence while still detecting material
    // score, confidence, weight, ordering, and structural changes.
    const priorities = rows(await readPriorities())
      .filter((entry) => projectionScopeLabel === null || scopedIssueIds.has(entry.issue_id))
      .map(normalizeBeadsPriorityAnalytics)
    const gatesByIssue = {}
    for (const issue of sortCanonicalRows(issues)) {
      if (!issue?.id) throw new Error('canonical Beads issue is missing id')
      gatesByIssue[issue.id] = sortCanonicalRows(rows(await readGates(issue)))
    }
    const normalized = {
      issues: sortCanonicalRows(issues),
      readyIssues: sortCanonicalRows(readyIssues),
      priorities: sortCanonicalRows(priorities),
      gatesByIssue,
    }
    return {
      ...normalized,
      snapshotDigest: canonicalBeadsSnapshotDigest(normalized.issues),
      epochDigest: sha256Canonical(normalized),
    }
  }

  for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
    const before = await observe()
    const after = await observe()
    if (before.epochDigest === after.epochDigest) {
      return {
        snapshot: { scope: 'all', complete: true, issues: after.issues },
        readyIssues: after.readyIssues,
        priorities: after.priorities,
        gatesByIssue: after.gatesByIssue,
        snapshotDigest: after.snapshotDigest,
        epochDigest: after.epochDigest,
        attempts: attempt,
      }
    }
  }
  throw new Error(`canonical Beads epoch changed during ${maxAttempts} observation attempts`)
}

function bindingSnapshot(path, allowMissing = false) {
  let fd
  try {
    fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW)
  } catch (error) {
    if (allowMissing && error.code === 'ENOENT') return null
    throw new Error('binding is unavailable or unsafe')
  }
  try {
    const metadata = fstatSync(fd)
    if (!metadata.isFile() || metadata.size > 64 * 1024 || metadata.mode & 0o077
      || (process.getuid && metadata.uid !== process.getuid())) throw new Error('binding must be a private owned regular file')
    const raw = readFileSync(fd, 'utf8'), values = {}
    for (const line of raw.split(/\r?\n/)) {
      const match = line.match(/^([A-Z0-9_]+)=([A-Za-z0-9._-]*)(?:[ \t]+#.*)?$/)
      if (!match && /^(HSM_COMPANY_ID|HSM_PRINCIPAL_TOKEN|HSM_BEADS_OUTBOX_EXECUTOR_TOKEN)=/.test(line)) {
        throw new Error('binding authority fields require unquoted safe values')
      }
      if (!match) continue
      if (Object.hasOwn(values, match[1]) && ['HSM_COMPANY_ID', 'HSM_PRINCIPAL_TOKEN', 'HSM_BEADS_OUTBOX_EXECUTOR_TOKEN'].includes(match[1])) {
        throw new Error('binding contains an ambiguous authority field')
      }
      values[match[1]] = match[2]
    }
    return { raw, values, ino: metadata.ino, dev: metadata.dev, mode: metadata.mode & 0o777 }
  } finally { closeSync(fd) }
}

function readBinding() {
  return bindingSnapshot(bindingPath, true)?.values ?? {}
}

export async function checkOrRefreshBinding({
  mode = 'check', selectedBindingPath = bindingPath, expectedWorkspace = workspaceRoot,
  selectedCompanyId = '', selectedPrincipalToken = '', selectedTransportBearer = transportBearer,
  apiBase = base, fetchImpl = fetch,
} = {}) {
  if (!['check', 'refresh'].includes(mode)) throw new Error('binding mode must be check or refresh')
  const result = { schema: 'hsm.company_os.beads_binding_check.v1', status: 'failed',
    transport: 'unverified', principal: 'unverified', workspace: 'unverified', refreshed: false,
    claim_boundary: 'Transport, principal identity and workspace only; executor heartbeat/claim/close admission is unverified.' }
  const fail = (check, code, httpStatus) => ({ ...result, check, code, ...(httpStatus ? { http_status: httpStatus } : {}) })
  let release, staging
  try {
    if (mode === 'refresh') {
      try { release = acquireSyncProcessLock(projectionSyncLockPath(selectedBindingPath)) }
      catch { return fail('binding', 'binding_locked') }
    }
    let snapshot
    try { snapshot = bindingSnapshot(selectedBindingPath) }
    catch { return fail('binding', 'unsafe_or_unavailable_binding') }
    const id = selectedCompanyId || snapshot.values.HSM_COMPANY_ID
    const token = selectedPrincipalToken || snapshot.values.HSM_PRINCIPAL_TOKEN
    if (!/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(id ?? '') || id !== snapshot.values.HSM_COMPANY_ID) {
      return fail('binding', 'company_selection_mismatch')
    }
    if (!token || !/^[A-Za-z0-9._-]+$/.test(token)) return fail('principal', 'principal_credential_required')
    if (!selectedTransportBearer || /\s/.test(selectedTransportBearer)) return fail('transport', 'transport_credential_required')
    const transportHeaders = { accept: 'application/json', authorization: `Bearer ${selectedTransportBearer}` }
    const headers = { ...transportHeaders,
      'x-hsm-principal-token': token, 'x-hsm-principal-company-id': id }
    const get = async (path, check, selectedHeaders = headers) => {
      try {
        const response = await fetchImpl(`${apiBase.replace(/\/$/, '')}${path}`, {
          method: 'GET', headers: selectedHeaders, redirect: 'error', signal: AbortSignal.timeout(15_000),
        })
        if (!response.ok) return { failure: fail(check, 'credential_or_api_rejected', response.status) }
        return { value: await response.json() }
      } catch { return { failure: fail(check, 'request_unavailable') } }
    }
    const health = await get('/api/company/health', 'transport', transportHeaders)
    if (health.failure) return health.failure
    result.transport = 'verified'
    const session = await get(`/api/company/companies/${id}/work-packages/principal-session`, 'principal')
    if (session.failure) return session.failure
    if (session.value?.ok !== true || session.value.company_id !== id || typeof session.value.principal !== 'string' || !session.value.principal.trim()) {
      return fail('principal', 'principal_session_mismatch')
    }
    result.principal = 'verified'
    const envelope = await get(`/api/company/companies/${id}`, 'workspace')
    if (envelope.failure) return envelope.failure
    const company = envelope.value?.company ?? envelope.value
    if (company?.id !== id || typeof company.hsmii_home !== 'string' || !isAbsolute(company.hsmii_home)
      || resolve(company.hsmii_home) !== resolve(expectedWorkspace)) return fail('workspace', 'company_workspace_mismatch')
    result.workspace = 'verified'
    if (mode === 'refresh') {
      const updated = /^HSM_PRINCIPAL_TOKEN=/m.test(snapshot.raw)
        ? snapshot.raw.replace(/^(HSM_PRINCIPAL_TOKEN=)[A-Za-z0-9._-]*/m, (_match, prefix) => `${prefix}${token}`)
        : `${snapshot.raw}${snapshot.raw.endsWith('\n') ? '' : '\n'}HSM_PRINCIPAL_TOKEN=${token}\n`
      staging = `${selectedBindingPath}.${randomUUID()}.tmp`
      const fd = openSync(staging, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL, snapshot.mode)
      try { writeFileSync(fd, updated); fsyncSync(fd) } finally { closeSync(fd) }
      chmodSync(staging, snapshot.mode)
      let current
      try { current = bindingSnapshot(selectedBindingPath) } catch { return fail('binding', 'binding_changed') }
      if (current.raw !== snapshot.raw || current.ino !== snapshot.ino || current.dev !== snapshot.dev || current.mode !== snapshot.mode) {
        return fail('binding', 'binding_changed')
      }
      renameSync(staging, selectedBindingPath)
      staging = null
      result.refreshed = true
    }
    return { ...result, status: 'verified' }
  } catch { return fail('binding', 'local_refresh_failed') }
  finally {
    if (staging) { try { unlinkSync(staging) } catch { /* Preserve the binding on cleanup failure. */ } }
    release?.()
  }
}

let binding = readBinding()
let companyId = process.env.HSM_COMPANY_ID || binding.HSM_COMPANY_ID || ''
let principalToken = process.env.HSM_PRINCIPAL_TOKEN || binding.HSM_PRINCIPAL_TOKEN || ''
const executorToken = process.env.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN || binding.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN || ''
const authHome = process.env.HSM_COMPANY_OS_AUTH_HOME || process.env.HSMII_HOME || resolve(homedir(), '.hsmii')
const bearerPath = process.env.HSM_COMPANY_API_BEARER_FILE
  || resolve(authHome, 'company-os-api.bearer')
const transportBearer = (
  process.env.HSM_COMPANY_API_BEARER_TOKEN
  || process.env.HSM_COMPANY_API_TOKEN
  || (existsSync(bearerPath) ? readFileSync(bearerPath, 'utf8') : '')
).trim()

function safeBindingValue(name, value, required = true) {
  if ((!value && required) || (value && !/^[A-Za-z0-9._-]+$/.test(value))) {
    throw new Error(`${name} is not safe to persist in the local binding`)
  }
  return value
}

function writeBinding() {
  const lines = [
    '# Local canonical binding for scripts/open-br-bv-tldraw.sh (gitignored).',
    `HSM_COMPANY_ID=${safeBindingValue('HSM_COMPANY_ID', companyId)}`,
    `HSM_PRINCIPAL_TOKEN=${safeBindingValue('HSM_PRINCIPAL_TOKEN', principalToken, false)}`,
    `HSM_BEADS_OUTBOX_EXECUTOR_TOKEN=${safeBindingValue('HSM_BEADS_OUTBOX_EXECUTOR_TOKEN', executorToken)}`,
    'HSM_FLYWHEEL_AGENT_REF=codex',
    '',
  ]
  writeFileSync(bindingPath, lines.join('\n'), { encoding: 'utf8', mode: 0o600 })
  chmodSync(bindingPath, 0o600)
}

async function request(path, { method = 'GET', body, evidence = false } = {}) {
  const headers = { accept: 'application/json' }
  if (body !== undefined) headers['content-type'] = 'application/json'
  if (principalToken) headers['x-hsm-principal-token'] = principalToken
  // Principal-token authentication is company-bound.  Mutating projection
  // routes require the explicit company binding alongside the bearer so a
  // stale token cannot be replayed against another tenant.  The read-only
  // paths remain valid without this header when no company has been selected.
  if (companyId) headers['x-hsm-principal-company-id'] = companyId
  if (transportBearer) headers.authorization = `Bearer ${transportBearer}`
  if (evidence) headers['x-hsm-beads-outbox-executor'] = executorToken
  const response = await fetch(`${base}${path}`, {
    method,
    headers,
    redirect: 'error',
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(15_000),
  })
  const text = await response.text()
  let value = null
  try { value = text ? JSON.parse(text) : null } catch { value = { error: text } }
  if (!response.ok) {
    throw new Error(`${method} ${path} returned HTTP ${response.status}`)
  }
  return value
}

async function requestAllPages(path, key, { limit = 200, query = {} } = {}) {
  const collected = []
  for (let offset = 0; ; offset += limit) {
    const params = new URLSearchParams()
    for (const [name, value] of Object.entries({ ...query, limit, offset })) {
      if (value !== undefined && value !== null && value !== '') params.set(name, String(value))
    }
    const envelope = await request(`${path}?${params.toString()}`)
    const page = rows(envelope?.[key] ?? envelope)
    collected.push(...page)
    if (page.length < limit) return collected
  }
}

async function recordProjectionEvent(eventType, { sourceRevision = null, summary = {}, errorClass = null } = {}) {
  if (!companyId || !activeReconciliationId) return
  await request(`/api/company/companies/${companyId}/flywheel/projection-reconciliation-events`, {
    method: 'POST',
    evidence: true,
    body: {
      reconciliation_id: activeReconciliationId,
      event_type: eventType,
      source_revision: sourceRevision,
      summary,
      error_class: errorClass,
    },
  })
}

async function recordActiveProjectionFailure(error) {
  if (!activeReconciliationId) return
  const errorClass = String(error?.name || 'Error').replace(/[^A-Za-z0-9_.:-]/g, '_').slice(0, 128)
  try {
    const projectionSummary = error?.projectionSummary
    const summary = projectionSummary && typeof projectionSummary === 'object' && !Array.isArray(projectionSummary)
      ? { ...projectionSummary, retryable: true }
      : { retryable: true }
    await recordProjectionEvent('failed', { errorClass, summary })
  } catch (recordError) {
    process.stderr.write(`Could not persist Beads projection failure health: ${recordError.message}\n`)
  } finally {
    activeReconciliationId = null
  }
}

function requiredSkill(issue) {
  const labels = new Set((issue.labels ?? []).map((label) => String(label).toLowerCase()))
  if ([...labels].some((label) => ['security', 'governance', 'sandbox'].includes(label))) return 'security-engineering'
  if ([...labels].some((label) => ['console', 'frontend', 'ui', 'ux'].includes(label))) return 'frontend-design'
  if ([...labels].some((label) => ['docs', 'documentation'].includes(label))) return 'technical-writing'
  if ([...labels].some((label) => ['beads', 'flywheel'].includes(label))) return 'beads-operations'
  if ([...labels].some((label) => ['agent-runtime', 'rust', 'backend'].includes(label))) return 'rust'
  return 'hsm-ii-engineering'
}

export function worldRepairReference(issue, companyId) {
  const ref = issue?.external_ref
  if (typeof ref !== 'string' || !ref.startsWith('companyos-world-repair:')) return null
  const match = /^companyos-world-repair:([0-9a-f-]{36}):([0-9a-f-]{36})$/.exec(ref)
  if (!match || match[1] !== companyId) throw new Error('refused malformed or cross-company world repair projection')
  return { companyId: match[1], episodeId: match[2] }
}

export function projectionCapabilityRefs(issue) {
  const labels = Array.isArray(issue?.labels) ? issue.labels : []
  return [
    ...(issue?.external_ref?.startsWith('companyos-world-repair:') ? [
      { kind: 'tool', ref: 'company_world_inspect' },
      { kind: 'tool', ref: 'company_world_history' },
      { kind: 'tool', ref: 'company_world_propose' },
      { kind: 'tool', ref: 'company_world_repair' },
    ] : [{ kind: 'skill', ref: requiredSkill(issue) }]),
    { kind: 'ticket', ref: issue.id },
    ...(labels.includes('company-os-auto') ? [{ kind: 'mode', ref: 'unattended' }] : []),
    ...labels.slice(0, 12).map((label) => ({ kind: 'label', ref: label })),
  ]
}

export function canonicalBeadsGateRows(value) {
  if (Array.isArray(value)) return value
  if (Array.isArray(value?.results)) return value.results
  if (!Array.isArray(value?.gated_transitions)) throw new Error('invalid canonical Beads gate response')
  const requirements = value.gated_transitions.flatMap((transition) => transition.gates.map((gate) => ({
    gate: gate.gate,
    passed: gate.satisfied === true,
    from_status: transition.from,
    to_status: transition.to,
    source: 'required_transition',
  })))
  const latest = new Map()
  for (const gate of value.history ?? []) {
    if (gate.from_status !== value.current_status || gate.to_status === 'closed') continue
    const key = `${gate.gate}:${gate.to_status}`
    if (!latest.has(key) || latest.get(key).id < gate.id) latest.set(key, gate)
  }
  return [...requirements, ...latest.values(), ...(value.legacy_results ?? [])]
}

export function canonicalGateSummary(gates) {
  const allRows = Array.isArray(gates) ? gates : []
  const closeRows = allRows.filter((gate) => gate.to_status === 'closed')
  const rows = allRows.filter((gate) => gate.to_status !== 'closed')
  const passed = rows.filter((gate) => gate?.passed === true).length
  const failed = rows.filter((gate) => gate?.passed === false).length
  return {
    status: failed > 0 ? 'failing' : rows.length > 0 ? 'passing' : 'not_recorded',
    // Claim eligibility consumes these two canonical fields. An issue with no
    // required gates is vacuously eligible; any recorded failing gate blocks.
    all_required_passed: failed === 0,
    critical: failed,
    passed,
    failed,
    total: rows.length,
    ...(closeRows.length ? { closure: { all_required_passed: closeRows.every((gate) => gate.passed === true), required: closeRows.length, passed: closeRows.filter((gate) => gate.passed === true).length } } : {}),
  }
}

function taskState(issue, readyIds, currentState, linkedTaskCount) {
  // These rows are advisory selector projections, not execution receipts.
  // Retire a projection when its authoritative Bead closes; only the governed
  // run -> completion -> external-close saga may mark a Company OS task done.
  if (issue?.status === 'closed' || issue?.status === 'tombstone') {
    return ['done', 'closed'].includes(currentState) ? currentState : 'cancelled'
  }
  // A single linked projection remains runnable after the governed claim
  // moves its Bead from ready/open to in_progress. Execution admission still
  // requires the exact applied outbox claim; this only prevents the projection
  // watcher from racing that handoff by rewriting the task to blocked.
  if (issue?.status === 'in_progress' && linkedTaskCount === 1) {
    return ['in_progress', 'close_pending'].includes(currentState) ? currentState : 'open'
  }
  return readyIds.has(issue.id) ? 'open' : 'blocked'
}

export function planFullSnapshotProjection({
  snapshot,
  readyIds,
  correlations,
  tasks,
  runs,
  sourceRevision,
}) {
  if (!snapshot) throw new Error('canonical full Beads snapshot is unavailable; refusing projection')
  if (snapshot.scope !== 'all') throw new Error('canonical Beads snapshot must declare scope=all')
  if (snapshot.complete !== true) throw new Error('canonical Beads snapshot must be explicitly complete')
  if (!Array.isArray(snapshot.issues)) throw new Error('canonical full Beads snapshot has no issue rows')
  if (!(readyIds instanceof Set)) throw new Error('readyIds must be a Set')
  if (!Array.isArray(correlations) || !Array.isArray(tasks) || !Array.isArray(runs)) {
    throw new Error('projection inputs must be complete arrays')
  }
  if (!sourceRevision || typeof sourceRevision !== 'string') {
    throw new Error('exact source revision is required for projection planning')
  }

  const issueById = new Map(snapshot.issues.map((issue) => [issue.id, issue]))
  const taskById = new Map(tasks.map((task) => [task.id, task]))
  const linkedTaskCountByBead = new Map()
  for (const correlation of correlations) {
    if (correlation.phase !== 'linked' || correlation.provenance !== 'canonical_br_bv_opener') continue
    linkedTaskCountByBead.set(
      correlation.bead_id,
      (linkedTaskCountByBead.get(correlation.bead_id) ?? 0) + 1,
    )
  }
  const activeRunByTask = new Map(
    runs
      .filter((run) => (
        run.status === 'running'
        && (run.external_system === 'hsm' || run.external_system === 'hsm_auto')
      ))
      .map((run) => [run.task_id, run]),
  )
  const updates = []
  const deferred = []
  const observations = []

  for (const correlation of correlations) {
    if (correlation.phase !== 'linked' || correlation.provenance !== 'canonical_br_bv_opener') continue
    const beadId = correlation.bead_id
    const task = taskById.get(correlation.task_id)
    if (!task) continue
    const issue = issueById.get(beadId)
    if (!issue) {
      throw new Error(`canonical full Beads snapshot is missing linked issue ${beadId}`)
    }
    const desired = taskState(issue, readyIds, task.state, linkedTaskCountByBead.get(beadId) ?? 0)
    const revision = `${sourceRevision};bead:${issue?.updated_at ?? 'absent'}`
    observations.push({
      beadId,
      taskId: task.id,
      canonicalStatus: issue.status,
      observedExecutionState: task.state,
      desiredExecutionState: desired,
      sourceRevision: revision,
    })
    if (task.state === 'close_pending') {
      deferred.push({ beadId, taskId: task.id, reason: 'close_pending' })
      continue
    }
    const activeRun = activeRunByTask.get(task.id)
    if (activeRun) {
      deferred.push({
        beadId,
        taskId: task.id,
        reason: 'active_authoritative_run',
        runId: activeRun.id,
        externalSystem: activeRun.external_system,
      })
      continue
    }

    if (task.state === desired) continue
    updates.push({
      beadId,
      taskId: task.id,
      fromState: task.state,
      toState: desired,
      sourceRevision: revision,
      reason: `canonical full-snapshot projection at ${revision}`,
    })
  }

  return { updates, deferred, observations }
}

export function requireZeroDeferredProjectionDrift(projectionPlan) {
  const deferred = Array.isArray(projectionPlan?.deferred) ? projectionPlan.deferred : []
  if (deferred.length === 0) return
  const deferredReasons = {}
  for (const entry of deferred) {
    const reason = String(entry?.reason || 'unknown')
    deferredReasons[reason] = (deferredReasons[reason] ?? 0) + 1
  }
  const error = new Error(`Beads projection has ${deferred.length} deferred drift item(s)`)
  error.name = 'ProjectionDriftError'
  error.projectionSummary = {
    unresolvedProjectionDrift: deferred.length,
    deferredReasons,
  }
  throw error
}

export async function runBoundedPeriodic({
  iterations,
  intervalMs,
  runOnce,
  continueOnError = false,
  onError = () => {},
  sleep = (milliseconds) => new Promise((resolveSleep) => setTimeout(resolveSleep, milliseconds)),
}) {
  if (!Number.isSafeInteger(iterations) || iterations <= 0) {
    throw new Error('periodic iterations must be a finite positive integer')
  }
  if (!Number.isSafeInteger(intervalMs) || intervalMs <= 0) {
    throw new Error('periodic intervalMs must be a positive integer')
  }
  if (typeof runOnce !== 'function') throw new Error('periodic runOnce must be a function')

  const results = []
  for (let iteration = 0; iteration < iterations; iteration += 1) {
    // Awaiting each complete run before sleeping is the in-process overlap fence.
    try {
      results.push(await runOnce())
    } catch (error) {
      if (!continueOnError) throw error
      onError(error, iteration)
      results.push(null)
    }
    if (iteration + 1 < iterations) await sleep(intervalMs)
  }
  return results
}

function processIsAlive(pid) {
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    return error?.code !== 'ESRCH'
  }
}

export function acquireSyncProcessLock(
  lockPath,
  { pid = process.pid, isProcessAlive = processIsAlive } = {},
) {
  for (let attempt = 0; attempt < 2; attempt += 1) {
    try {
      const descriptor = openSync(lockPath, 'wx', 0o600)
      writeFileSync(descriptor, `${pid}\n`, 'utf8')
      closeSync(descriptor)
      return () => {
        try {
          if (readFileSync(lockPath, 'utf8').trim() === String(pid)) unlinkSync(lockPath)
        } catch (error) {
          if (error?.code !== 'ENOENT') throw error
        }
      }
    } catch (error) {
      if (error?.code !== 'EEXIST') throw error
      const metadata = lstatSync(lockPath)
      if (metadata.isSymbolicLink() || !metadata.isFile()) {
        throw new Error(`refusing unsafe Beads sync lock: ${lockPath}`)
      }
      const owner = Number(readFileSync(lockPath, 'utf8').trim())
      if (!Number.isSafeInteger(owner) || owner <= 0 || isProcessAlive(owner)) {
        throw new Error(`another Beads projection sync owns ${lockPath}`)
      }
      unlinkSync(lockPath)
    }
  }
  throw new Error(`could not acquire Beads projection sync lock: ${lockPath}`)
}

export function projectionSyncLockPath(selectedBindingPath) {
  return `${resolve(selectedBindingPath)}.sync.lock`
}

async function syncOnce() {
  if (!executorToken) throw new Error('HSM_BEADS_OUTBOX_EXECUTOR_TOKEN is required')
  await request('/api/company/health')

  if (!companyId) {
    const companies = (await request('/api/company/companies')).companies ?? []
    const existing = companies.find((company) => company.slug === 'hsm-ii-control-plane')
    if (existing) {
      throw new Error('hsm-ii-control-plane already exists but no explicit local binding is available')
    }
    const created = await request('/api/company/companies', {
      method: 'POST',
      body: {
        slug: 'hsm-ii-control-plane',
        display_name: 'HSM-II Control Plane',
        hsmii_home: workspaceRoot,
      },
    })
    companyId = created.company.id
    principalToken = created.bootstrap?.governance?.principal_token ?? ''
    if (!principalToken) throw new Error('company bootstrap returned no owner principal token')
    writeBinding()
  }

  activeReconciliationId = randomUUID()
  await recordProjectionEvent('started', {
    summary: { trigger: process.argv.includes('--watch') ? 'periodic' : 'startup' },
  })

  const companyEnvelope = await request(`/api/company/companies/${encodeURIComponent(companyId)}`)
  const company = companyEnvelope.company ?? companyEnvelope
  if (company.hsmii_home && resolve(company.hsmii_home) !== workspaceRoot) {
    throw new Error(`bound company workspace is ${company.hsmii_home}, expected ${workspaceRoot}`)
  }

  const agents = (await request(`/api/company/companies/${companyId}/agents?limit=500`)).agents ?? []
  if (!agents.some((agent) => agent.name.toLowerCase() === 'codex' && agent.status === 'active')) {
    await request(`/api/company/companies/${companyId}/agents`, {
      method: 'POST',
      body: {
        name: 'codex',
        role: 'worker',
        title: 'HSM-II engineering agent',
        adapter_type: 'hsm_native_worker',
        capabilities: 'hsm-ii-engineering,rust,frontend-design,technical-writing,security-engineering,beads-operations',
        adapter_config: { paperclip: { skills: ['systematic-debugging', 'codebase-inspection'] } },
        briefing: 'Works from the canonical br/bv engineering ledger; Flywheel recommendations remain advisory.',
      },
    })
  }

  const beadEpoch = await readStableBeadsEpoch({
    projectionScopeLabel: process.env.HSM_BR_BV_PROJECTION_SCOPE_LABEL || null,
    readFullSnapshot: () => runJson('br', [...brBase, 'list', '--all', '--json']),
    readReadyIssues: () => runJson('br', [...brBase, 'ready', '--json']),
    readPriorities: () => runJson('bv', ['--robot-priority', '--format', 'json']).recommendations ?? [],
    readGates: (issue) => canonicalBeadsGateRows(runJson('br', [...brBase, 'gate', 'list', issue.id, '--robot'])),
  })
  const fullSnapshot = beadEpoch.snapshot
  const allIssues = fullSnapshot.issues
  const readyIssues = beadEpoch.readyIssues
  const readyIds = new Set(readyIssues.map((issue) => issue.id))
  const priorities = beadEpoch.priorities
  const priorityById = new Map(priorities.map((entry) => [entry.issue_id, entry]))
  const correlations = await requestAllPages(
    `/api/company/companies/${companyId}/beads/correlations`,
    'correlations',
    { limit: 500 },
  )
  const linkedByBead = new Map()
  for (const entry of correlations) {
    if (entry.phase !== 'linked' || !['canonical_br_bv_opener', 'world_repair'].includes(entry.provenance)) continue
    const existing = linkedByBead.get(entry.bead_id) ?? []
    existing.push(entry)
    linkedByBead.set(entry.bead_id, existing)
  }
  const tasks = await requestAllPages(`/api/company/companies/${companyId}/tasks`, 'tasks', { limit: 500 })
  const taskById = new Map(tasks.map((task) => [task.id, task]))
  let createdTasks = 0
  let stateUpdates = 0
  let evidenceSnapshots = 0

  for (const issue of allIssues) {
    // The publication observation owns atomic repair task creation/linking.
    // Never mint a generic engineering task while that handoff is pending.
    if (worldRepairReference(issue, companyId)) continue
    if ((linkedByBead.get(issue.id) ?? []).length > 0) continue
    const created = await request(`/api/company/companies/${companyId}/tasks`, {
      method: 'POST',
      body: {
        title: `${issue.id}: ${issue.title}`,
        specification: [
          `Canonical Bead: ${issue.id}`,
          issue.description || '',
          issue.acceptance_criteria ? `Acceptance: ${issue.acceptance_criteria}` : '',
          'This Company OS row is a selector projection; br remains engineering task authority.',
        ].filter(Boolean).join('\n\n'),
        owner_persona: 'codex',
        priority: 100 - Math.max(0, Number(issue.priority ?? 4)) * 10,
        capability_refs: projectionCapabilityRefs(issue),
        source: 'beads',
        source_ref: issue.id,
        dedupe_keys: [`bead:${issue.id}`],
        actor: 'owner',
      },
    })
    const task = created.task ?? created
    const linked = await request(`/api/company/companies/${companyId}/beads/correlations`, {
      method: 'POST',
      body: { bead_id: issue.id, task_id: task.id, provenance: 'canonical_br_bv_opener', actor: 'owner' },
    })
    linkedByBead.set(issue.id, [linked.correlation])
    taskById.set(task.id, task)
    createdTasks += 1
  }

  // Projection tasks are advisory input by default. Only Beads carrying the
  // explicit `company-os-auto` label receive mode=unattended and can enter the
  // canonical leased worker; every other projection remains non-executable.
  // A task-bound canonical hsm run (and any historical hsm_auto run) may only
  // be terminalized by its private finalizer/reconciler. Observe and defer
  // these tasks while that authoritative lane owns the task state.
  const linkedCorrelations = [...linkedByBead.values()].flat()
  const linkedTaskIds = new Set(linkedCorrelations.map((entry) => entry.task_id))
  const companyRuns = await requestAllPages(
    `/api/company/companies/${companyId}/agent-runs`,
    'runs',
    { limit: 200, query: { status: 'running' } },
  )
  const runningMirrorRuns = companyRuns.filter((run) => (
    run.status === 'running'
      && (run.external_system === 'hsm' || run.external_system === 'hsm_auto')
      && linkedTaskIds.has(run.task_id)
  ))
  const runningMirrorRunEvidence = runningMirrorRuns.map((run) => ({
    runId: run.id,
    taskId: run.task_id,
    status: run.status,
    externalSystem: run.external_system,
    disposition: 'deferred_to_authoritative_run_finalizer',
  }))
  const gitRevision = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim()
  const sourceRevision = beadsEpochSourceRevision(beadEpoch.snapshotDigest, beadEpoch.epochDigest)
  const projectionPlan = planFullSnapshotProjection({
    snapshot: fullSnapshot,
    readyIds,
    correlations: linkedCorrelations,
    tasks: [...taskById.values()],
    runs: companyRuns,
    sourceRevision,
  })
  requireZeroDeferredProjectionDrift(projectionPlan)
  const mirrorStateUpdatesDeferred = projectionPlan.deferred
    .filter((entry) => entry.reason === 'active_authoritative_run').length

  for (const update of projectionPlan.updates) {
    await request(`/api/company/tasks/${update.taskId}/state`, {
      method: 'PATCH',
      body: {
        state: update.toState,
        expected_state: update.fromState,
        actor: 'owner',
        reason: update.reason,
        source_revision: update.sourceRevision,
      },
    })
    stateUpdates += 1
  }

  const capturedAt = new Date()
  const expiresAt = new Date(capturedAt.getTime() + 15 * 60 * 1000)
  for (const issue of allIssues) {
    const issueCorrelations = linkedByBead.get(issue.id) ?? []
    if (issueCorrelations.length === 0) continue
    const gates = beadEpoch.gatesByIssue[issue.id] ?? []
    const graph = priorityById.get(issue.id) ?? null
    for (const correlation of issueCorrelations) {
      await request(`/api/company/companies/${companyId}/flywheel/bead-evidence`, {
        method: 'POST',
        evidence: true,
        body: {
          bead_id: issue.id,
          task_id: correlation.task_id,
          canonical_status: issue.status,
          captured_at: capturedAt.toISOString(),
          expires_at: expiresAt.toISOString(),
          gate_summary: canonicalGateSummary(gates),
          capacity_summary: {
            source: 'bv_priority',
            impact_score: graph?.impact_score ?? graph?.score ?? null,
            confidence: graph?.confidence ?? null,
            what_if: graph?.what_if ?? null,
          },
          // The API binds evidence to the exact complete snapshot + epoch.
          // `issue.updated_at` is already inside the snapshot digest and the
          // bead identity is a separate canonical field; suffixes would make
          // this no longer a verifiable epoch revision.
          source_revision: sourceRevision,
        },
      })
      evidenceSnapshots += 1
    }
  }

  writeBinding()
  const summary = {
    companyId,
    agentRef: 'codex',
    readyBeads: readyIssues.length,
    canonicalBeads: allIssues.length,
    linkedProjections: linkedCorrelations.length,
    createdTasks,
    stateUpdates,
    evidenceSnapshots,
    runningMirrorRunsObserved: runningMirrorRuns.length,
    mirrorStateUpdatesDeferred,
    unresolvedProjectionDrift: projectionPlan.deferred.length,
    runningMirrorRunEvidence,
    canonicalSnapshotDigest: beadEpoch.snapshotDigest,
    canonicalEpochDigest: beadEpoch.epochDigest,
    canonicalEpochAttempts: beadEpoch.attempts,
    codeRevision: `git:${gitRevision}`,
  }
  await recordProjectionEvent('succeeded', { sourceRevision, summary })
  activeReconciliationId = null
  process.stdout.write(`${JSON.stringify(summary)}\n`)
  return summary
}

function parseCliOptions(argv) {
  const options = { watch: false, intervalMs: null, iterations: null, bindingMode: null }
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index]
    if (argument === '--check-binding' || argument === '--refresh-binding') {
      if (options.bindingMode) throw new Error('choose only one binding maintenance mode')
      options.bindingMode = argument === '--check-binding' ? 'check' : 'refresh'
    } else if (argument === '--watch') {
      options.watch = true
    } else if (argument === '--interval-ms') {
      options.intervalMs = Number(argv[index += 1])
    } else if (argument.startsWith('--interval-ms=')) {
      options.intervalMs = Number(argument.slice('--interval-ms='.length))
    } else if (argument === '--max-iterations') {
      options.iterations = Number(argv[index += 1])
    } else if (argument.startsWith('--max-iterations=')) {
      options.iterations = Number(argument.slice('--max-iterations='.length))
    } else {
      throw new Error(`unknown argument: ${argument}`)
    }
  }
  if (options.bindingMode && (options.watch || options.intervalMs !== null || options.iterations !== null)) {
    throw new Error('binding maintenance cannot run with synchronization or watch options')
  }
  if (options.watch && options.intervalMs === null) {
    throw new Error('--watch requires --interval-ms')
  }
  if (!options.watch && (options.intervalMs !== null || options.iterations !== null)) {
    throw new Error('--interval-ms and --max-iterations require --watch')
  }
  return options
}

const invokedPath = process.argv[1] ? resolve(process.argv[1]) : ''
if (invokedPath === fileURLToPath(import.meta.url)) {
  const options = parseCliOptions(process.argv.slice(2))
  if (options.bindingMode) {
    const result = await checkOrRefreshBinding({ mode: options.bindingMode,
      selectedCompanyId: companyId, selectedPrincipalToken: principalToken })
    process.stdout.write(`${JSON.stringify(result)}\n`)
    process.exit(result.status === 'verified' ? 0 : 1)
  }
  const lockPath = projectionSyncLockPath(bindingPath)
  const releaseLock = acquireSyncProcessLock(lockPath)
  try {
    const supervisedSyncOnce = async () => {
      try {
        return await syncOnce()
      } catch (error) {
        await recordActiveProjectionFailure(error)
        throw error
      }
    }
    if (options.watch) {
      await runBoundedPeriodic({
        iterations: options.iterations ?? Number.MAX_SAFE_INTEGER,
        intervalMs: options.intervalMs,
        runOnce: supervisedSyncOnce,
        continueOnError: true,
        onError: (error) => process.stderr.write(`Beads projection sync failed closed; retrying: ${error.message}\n`),
      })
    } else {
      await supervisedSyncOnce()
    }
  } finally {
    releaseLock()
  }
}
