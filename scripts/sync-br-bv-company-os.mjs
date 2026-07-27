#!/usr/bin/env node

import { execFileSync } from 'node:child_process'
import { chmodSync, existsSync, readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'

const root = process.cwd()
const bindingPath = resolve(root, '.env.br-bv.local')
const base = (process.env.HSM_CONSOLE_URL || 'http://127.0.0.1:3847').replace(/\/$/, '')
const brBase = ['--no-auto-flush', '--no-auto-import']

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

function readBinding() {
  if (!existsSync(bindingPath)) return {}
  const out = {}
  for (const line of readFileSync(bindingPath, 'utf8').split(/\r?\n/)) {
    const match = line.match(/^([A-Z0-9_]+)=([A-Za-z0-9._-]*)$/)
    if (match) out[match[1]] = match[2]
  }
  return out
}

let binding = readBinding()
let companyId = process.env.HSM_COMPANY_ID || binding.HSM_COMPANY_ID || ''
let principalToken = process.env.HSM_PRINCIPAL_TOKEN || binding.HSM_PRINCIPAL_TOKEN || ''
const executorToken = process.env.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN || binding.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN || ''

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
    'HSM_FRONTIER_MAX_DISPATCH=0',
    '',
  ]
  writeFileSync(bindingPath, lines.join('\n'), { encoding: 'utf8', mode: 0o600 })
  chmodSync(bindingPath, 0o600)
}

async function request(path, { method = 'GET', body, evidence = false } = {}) {
  const headers = { accept: 'application/json' }
  if (body !== undefined) headers['content-type'] = 'application/json'
  if (principalToken) headers['x-hsm-principal-token'] = principalToken
  if (evidence) headers['x-hsm-beads-outbox-executor'] = executorToken
  const response = await fetch(`${base}${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(15_000),
  })
  const text = await response.text()
  let value = null
  try { value = text ? JSON.parse(text) : null } catch { value = { error: text } }
  if (!response.ok) {
    throw new Error(`${method} ${path} returned HTTP ${response.status}: ${value?.error ?? text}`)
  }
  return value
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

function taskState(issue, readyIds) {
  // These rows are advisory selector projections, not execution receipts.
  // Retire a projection when its authoritative Bead closes; only the governed
  // run -> completion -> external-close saga may mark a Company OS task done.
  if (!issue || issue.status === 'closed') return 'cancelled'
  return readyIds.has(issue.id) ? 'open' : 'blocked'
}

async function main() {
  if (!executorToken) throw new Error('HSM_BEADS_OUTBOX_EXECUTOR_TOKEN is required')
  if (process.env.HSM_FRONTIER_MAX_DISPATCH !== '0') {
    throw new Error('the tldraw Flywheel mirror requires HSM_FRONTIER_MAX_DISPATCH=0')
  }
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
        hsmii_home: root,
      },
    })
    companyId = created.company.id
    principalToken = created.bootstrap?.governance?.principal_token ?? ''
    if (!principalToken) throw new Error('company bootstrap returned no owner principal token')
    writeBinding()
  }

  const companyEnvelope = await request(`/api/company/companies/${encodeURIComponent(companyId)}`)
  const company = companyEnvelope.company ?? companyEnvelope
  if (company.hsmii_home && resolve(company.hsmii_home) !== root) {
    throw new Error(`bound company workspace is ${company.hsmii_home}, expected ${root}`)
  }

  const agents = (await request(`/api/company/companies/${companyId}/agents?limit=500`)).agents ?? []
  if (!agents.some((agent) => agent.name.toLowerCase() === 'codex' && agent.status === 'active')) {
    await request(`/api/company/companies/${companyId}/agents`, {
      method: 'POST',
      body: {
        name: 'codex',
        role: 'worker',
        title: 'HSM-II engineering agent',
        capabilities: 'hsm-ii-engineering,rust,frontend-design,technical-writing,security-engineering,beads-operations',
        adapter_config: { paperclip: { skills: ['systematic-debugging', 'codebase-inspection'] } },
        briefing: 'Works from the canonical br/bv engineering ledger; Flywheel recommendations remain advisory.',
      },
    })
  }

  const allIssues = rows(runJson('br', [...brBase, 'list', '--all', '--json']))
  const issueById = new Map(allIssues.map((issue) => [issue.id, issue]))
  const readyIssues = rows(runJson('br', [...brBase, 'ready', '--json']))
  const readyIds = new Set(readyIssues.map((issue) => issue.id))
  const priorities = runJson('bv', ['--robot-priority', '--format', 'json']).recommendations ?? []
  const priorityById = new Map(priorities.map((entry) => [entry.issue_id, entry]))
  const correlations = (await request(`/api/company/companies/${companyId}/beads/correlations`)).correlations ?? []
  const linkedByBead = new Map(
    correlations
      .filter((entry) => entry.phase === 'linked' && entry.provenance === 'canonical_br_bv_opener')
      .map((entry) => [entry.bead_id, entry]),
  )
  const tasks = rows(await request(`/api/company/companies/${companyId}/tasks`))
  const taskById = new Map(tasks.map((task) => [task.id, task]))
  let createdTasks = 0
  let stateUpdates = 0
  let evidenceSnapshots = 0

  for (const issue of readyIssues) {
    if (linkedByBead.has(issue.id)) continue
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
        capability_refs: [
          { kind: 'skill', ref: requiredSkill(issue) },
          { kind: 'ticket', ref: issue.id },
          ...(issue.labels ?? []).slice(0, 12).map((label) => ({ kind: 'label', ref: label })),
        ],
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
    linkedByBead.set(issue.id, linked.correlation)
    taskById.set(task.id, task)
    createdTasks += 1
  }

  // Projection tasks are advisory input, never autonomous execution work.
  // A task-bound hsm_auto run may only be terminalized by its private canonical
  // auto-dispatch finalizer/reconciler. Generic agent-run PATCH deliberately
  // rejects that mutation, so observe and defer these tasks while the canonical
  // background reconciliation lane retires them.
  const linkedTaskIds = new Set([...linkedByBead.values()].map((entry) => entry.task_id))
  const runsEnvelope = await request(`/api/company/companies/${companyId}/agent-runs?limit=500`)
  const companyRuns = runsEnvelope.runs ?? runsEnvelope.agent_runs ?? []
  const runningMirrorRuns = companyRuns.filter((run) => (
    run.status === 'running'
      && run.external_system === 'hsm_auto'
      && linkedTaskIds.has(run.task_id)
  ))
  const runningMirrorTaskIds = new Set(runningMirrorRuns.map((run) => run.task_id))
  const runningMirrorRunEvidence = runningMirrorRuns.map((run) => ({
    runId: run.id,
    taskId: run.task_id,
    status: run.status,
    externalSystem: run.external_system,
    disposition: 'deferred_to_auto_dispatch_reconciler',
  }))
  let mirrorStateUpdatesDeferred = 0

  for (const [beadId, correlation] of linkedByBead) {
    const task = taskById.get(correlation.task_id)
    if (!task) continue
    if (task.state === 'close_pending') continue
    if (runningMirrorTaskIds.has(task.id)) {
      mirrorStateUpdatesDeferred += 1
      continue
    }
    const desired = taskState(issueById.get(beadId), readyIds)
    if (task.state !== desired) {
      await request(`/api/company/tasks/${task.id}/state`, {
        method: 'PATCH',
        body: { state: desired, actor: 'owner' },
      })
      task.state = desired
      stateUpdates += 1
    }
  }

  const capturedAt = new Date()
  const expiresAt = new Date(capturedAt.getTime() + 15 * 60 * 1000)
  const revision = execFileSync('git', ['rev-parse', '--short=12', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim()
  for (const issue of readyIssues) {
    const correlation = linkedByBead.get(issue.id)
    if (!correlation) continue
    const gates = runJson('br', [...brBase, 'gate', 'list', issue.id, '--json']).results ?? []
    const graph = priorityById.get(issue.id) ?? null
    await request(`/api/company/companies/${companyId}/flywheel/bead-evidence`, {
      method: 'POST',
      evidence: true,
      body: {
        bead_id: issue.id,
        task_id: correlation.task_id,
        captured_at: capturedAt.toISOString(),
        expires_at: expiresAt.toISOString(),
        gate_summary: {
          status: gates.some((gate) => gate.passed === false) ? 'failing' : gates.length ? 'passing' : 'not_recorded',
          passed: gates.filter((gate) => gate.passed === true).length,
          failed: gates.filter((gate) => gate.passed === false).length,
          total: gates.length,
        },
        capacity_summary: {
          source: 'bv_priority',
          impact_score: graph?.impact_score ?? graph?.score ?? null,
          confidence: graph?.confidence ?? null,
          what_if: graph?.what_if ?? null,
        },
        source_revision: `git:${revision};bead:${issue.updated_at ?? 'unknown'}`,
      },
    })
    evidenceSnapshots += 1
  }

  writeBinding()
  process.stdout.write(`${JSON.stringify({
    companyId,
    agentRef: 'codex',
    readyBeads: readyIssues.length,
    createdTasks,
    stateUpdates,
    evidenceSnapshots,
    runningMirrorRunsObserved: runningMirrorRuns.length,
    mirrorStateUpdatesDeferred,
    runningMirrorRunEvidence,
  })}\n`)
}

await main()
