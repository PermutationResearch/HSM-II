#!/usr/bin/env node

import { spawnSync } from 'node:child_process'
import { pathToFileURL } from 'node:url'

const SCHEMA = 'hsm.beads-ranking-consistency.v2'
const BR_READ_ONLY = ['--no-auto-import', '--no-auto-flush']
const INFORMATIONAL_DOCTOR_IDS = new Set([
  'dep.dead_closed_blocking_edges',
  'dep.fully_unblocked_open',
])
const DEPENDENCY_CONTRADICTION_CODES = new Set([
  'dependency_target_missing',
  'ready_blocked_overlap',
  'active_blocker_not_blocked',
  'unblocked_not_ready',
  'blocked_marked_ready',
  'unblocked_marked_blocked',
  'active_missing_from_plan',
  'ready_missing_from_plan',
  'ready_target_missing',
  'blocked_target_missing',
])

function runJson(command, args, { allowedStatuses = [0] } = {}) {
  const result = spawnSync(command, args, {
    cwd: process.cwd(),
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
  })
  if (result.error) throw result.error
  if (!allowedStatuses.includes(result.status)) {
    throw new Error(`${command} ${args.join(' ')} exited ${result.status}: ${result.stderr.trim()}`)
  }
  try {
    return JSON.parse(result.stdout)
  } catch (error) {
    throw new Error(`${command} ${args.join(' ')} returned invalid JSON: ${error.message}`)
  }
}

function rows(value) {
  if (Array.isArray(value)) return value
  return value?.issues ?? value?.items ?? []
}

function planIds(value) {
  const tracks = value?.plan?.tracks
  if (!Array.isArray(tracks)) throw new Error('bv --robot-plan did not return plan.tracks')
  return new Set(tracks.flatMap((track) => {
    if (!Array.isArray(track.items)) throw new Error('bv --robot-plan returned a track without items')
    return track.items.map((item) => item.id)
  }))
}

function idsFromDoctorMessage(message) {
  const list = String(message ?? '').split(':').slice(1).join(':')
  return [...new Set(list.split(',').map((value) => value.trim()).filter(Boolean))]
}

export function evaluateRankingConsistency({
  issues,
  dependenciesByIssue,
  readyIds,
  blockedIds,
  robotPlanIds,
  doctorFindings = [],
}) {
  const issueById = new Map(issues.map((issue) => [issue.id, issue]))
  const errors = []
  const addError = (code, issueId, message) => errors.push({ code, issue_id: issueId, message })

  const edgesFor = (issueId) => dependenciesByIssue.get(issueId) ?? []
  const directBlockerIds = (issueId) => edgesFor(issueId)
    .filter((dependency) => dependency.type === 'blocks' && dependency.issue_id === issueId)
    .map((dependency) => dependency.depends_on_id)
  const parentIds = (issueId) => edgesFor(issueId)
    .filter((dependency) => dependency.type === 'parent-child' && dependency.issue_id === issueId)
    .map((dependency) => dependency.depends_on_id)
  const childIds = (issueId) => edgesFor(issueId)
    .filter((dependency) => dependency.type === 'parent-child' && dependency.depends_on_id === issueId)
    .map((dependency) => dependency.issue_id)
  const hasUpstreamBlocker = (issueId, seen = new Set()) => {
    if (seen.has(issueId)) return false
    const nextSeen = new Set(seen).add(issueId)
    if (directBlockerIds(issueId).some((id) => issueById.get(id)?.status !== 'closed')) return true
    return parentIds(issueId).some((id) => hasUpstreamBlocker(id, nextSeen))
  }
  const effectiveBlockerIds = (issue) => {
    const direct = directBlockerIds(issue.id)
      .filter((id) => issueById.get(id)?.status !== 'closed')
    const inheritedParents = parentIds(issue.id)
      .filter((id) => hasUpstreamBlocker(id))
    const unfinishedEpicChildren = issue.issue_type === 'epic'
      ? childIds(issue.id).filter((id) => issueById.get(id)?.status !== 'closed')
      : []
    return [...new Set([...direct, ...inheritedParents, ...unfinishedEpicChildren])]
  }

  for (const issue of issues.filter((candidate) => candidate.status !== 'closed')) {
    const dependencies = dependenciesByIssue.get(issue.id)
    if (!Array.isArray(dependencies)) {
      addError('dependencies_missing', issue.id, 'Dependency evidence was not collected.')
      continue
    }
    const referencedIds = dependencies.flatMap((dependency) => [
      dependency.issue_id,
      dependency.depends_on_id,
    ])
    const missingTargets = referencedIds.filter((targetId) => !issueById.has(targetId))
    for (const targetId of missingTargets) {
      addError(
        'dependency_target_missing',
        issue.id,
        `Blocking dependency target ${targetId} does not exist.`,
      )
    }
    const activeBlockers = effectiveBlockerIds(issue)
    const isReady = readyIds.has(issue.id)
    const isBlocked = blockedIds.has(issue.id)

    if (isReady && isBlocked) {
      addError('ready_blocked_overlap', issue.id, 'Bead appears in both br ready and br blocked.')
    }
    if (issue.status === 'open' && activeBlockers.length > 0 && !isBlocked) {
      addError('active_blocker_not_blocked', issue.id, 'Open Bead has active blockers but is absent from br blocked.')
    }
    if (issue.status === 'open' && activeBlockers.length === 0 && !isReady) {
      addError('unblocked_not_ready', issue.id, 'Open Bead has no active blockers but is absent from br ready.')
    }
    if (activeBlockers.length > 0 && isReady) {
      addError('blocked_marked_ready', issue.id, 'Bead has an active blocker but appears in br ready.')
    }
    if (activeBlockers.length === 0 && isBlocked) {
      addError('unblocked_marked_blocked', issue.id, 'Bead has no active blockers but appears in br blocked.')
    }
    if (issue.status === 'in_progress' && activeBlockers.length === 0 && !robotPlanIds.has(issue.id)) {
      addError('active_missing_from_plan', issue.id, 'Unblocked in-progress Bead is absent from bv --robot-plan.')
    }
    if (isReady && !robotPlanIds.has(issue.id)) {
      addError('ready_missing_from_plan', issue.id, 'br ready Bead is absent from bv --robot-plan.')
    }
  }

  for (const id of readyIds) {
    if (!issueById.has(id)) addError('ready_target_missing', id, 'br ready returned an unknown Bead.')
  }
  for (const id of blockedIds) {
    if (!issueById.has(id)) addError('blocked_target_missing', id, 'br blocked returned an unknown Bead.')
  }

  const informationalFindings = []
  const retainedDoctorFindings = []
  const otherDoctorFindings = []
  for (const finding of doctorFindings) {
    if (!INFORMATIONAL_DOCTOR_IDS.has(finding.id)) {
      otherDoctorFindings.push(finding)
      continue
    }
    const findingIds = new Set(idsFromDoctorMessage(finding.message))
    const contradictions = errors.filter((error) => (
      DEPENDENCY_CONTRADICTION_CODES.has(error.code)
      && (findingIds.size === 0 || findingIds.has(error.issue_id))
    ))
    if (findingIds.size > 0 && contradictions.length === 0) {
      informationalFindings.push({
        ...finding,
        classification: 'legacy_doctor_false_positive',
        reason: 'Closed dependency targets are satisfied historical prerequisites and live ranking output is consistent.',
      })
      continue
    }
    retainedDoctorFindings.push({
      ...finding,
      classification: 'dependency_inconsistency',
      contradictions,
    })
  }

  return {
    schema_version: SCHEMA,
    ok: errors.length === 0 && retainedDoctorFindings.length === 0,
    counts: {
      issues: issues.length,
      ready: readyIds.size,
      blocked: blockedIds.size,
      robot_plan: robotPlanIds.size,
      filtered_doctor_findings: informationalFindings.length,
      retained_target_doctor_findings: retainedDoctorFindings.length,
      unrelated_doctor_findings: otherDoctorFindings.length,
    },
    errors,
    doctor: {
      informational_findings: informationalFindings,
      retained_target_findings: retainedDoctorFindings,
      other_findings: otherDoctorFindings,
    },
  }
}

export function collectLiveEvidence() {
  const issues = rows(runJson('br', ['list', '--all', '--limit', '0', '--json', ...BR_READ_ONLY]))
  const dependenciesByIssue = new Map()
  for (const issue of issues.filter((candidate) => candidate.status !== 'closed')) {
    dependenciesByIssue.set(
      issue.id,
      rows(runJson('br', [
        'dep',
        'list',
        issue.id,
        '--direction',
        'both',
        '--json',
        ...BR_READ_ONLY,
      ])),
    )
  }
  const readyIds = new Set(rows(runJson('br', ['ready', '--json', ...BR_READ_ONLY])).map((issue) => issue.id))
  const blockedIds = new Set(rows(runJson('br', ['blocked', '--limit', '0', '--json', ...BR_READ_ONLY])).map((issue) => issue.id))
  const robotPlan = runJson('bv', ['--robot-plan', '--format', 'json'])
  const doctor = runJson(
    'br',
    ['doctor', '--robot-triage', '--json', ...BR_READ_ONLY],
    { allowedStatuses: [0, 1] },
  )
  return {
    issues,
    dependenciesByIssue,
    readyIds,
    blockedIds,
    robotPlanIds: planIds(robotPlan),
    doctorFindings: doctor.findings ?? [],
  }
}

export function main() {
  const report = evaluateRankingConsistency(collectLiveEvidence())
  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`)
  if (!report.ok) process.exitCode = 1
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) main()
