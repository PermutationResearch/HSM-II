#!/usr/bin/env node

import { buildDecisionEnvelope } from './generate-br-bv-decision-envelope.mjs'
import { DependencyDag } from './lib/dependency-dag.mjs'

const envelope = await buildDecisionEnvelope()
const decisionsById = new Map(envelope.decisions.map((decision) => [decision.issue.id, decision]))

function classify(decision) {
  const labels = new Set(decision.issue.labels)
  const haystack = `${decision.issue.id} ${decision.issue.title}`.toLowerCase()
  if (decision.issue.id === 'hsm-th1' || decision.issue.id.startsWith('hsm-th1.') || labels.has('canonical-path') || labels.has('consolidation')) return 'canonical'
  if ([...labels].some((label) => ['crash-recovery', 'resume', 'memory', 'compaction'].includes(label)) || /recovery|resume|memory|compaction|dialogue/.test(haystack)) return 'recovery'
  if ([...labels].some((label) => ['company-os', 'governance', 'console', 'security', 'vcs', 'rollout', 'agent-flywheel', 'human-oversight'].includes(label)) || /sandbox|workspace isolation|broker|console|rollout|hashline/.test(haystack)) return 'governance'
  if ([...labels].some((label) => ['tools', 'mcp', 'search', 'bindings', 'sdk', 'runtime-expansion', 'web'].includes(label)) || /tool|search|binding|protocol|channel|advisor|embeddable|eval/.test(haystack)) return 'tools'
  return 'other'
}

function stateColor(decision) {
  if (decision.verdict.kind === 'reconcile' || decision.br.blocked) return 'red'
  if (decision.issue.status === 'in_progress') return 'orange'
  if (decision.verdict.kind === 'claim') return 'blue'
  return 'grey'
}

function compact(value, fallback = '—') {
  return value == null || value === '' ? fallback : String(value)
}

function compactList(value, fallback = 'none', limit = 3) {
  if (!Array.isArray(value) || value.length === 0) return fallback
  const items = value.slice(0, limit).map((item) => {
    if (typeof item === 'string') return item
    return item?.name ?? item?.id ?? String(item)
  })
  return items.join(' · ') + (value.length > limit ? ` · +${value.length - limit}` : '')
}

function operatorStateLabel(state) {
  return ({
    ready: 'READY NOW',
    needs_setup: 'NEEDS SETUP',
    running: 'RUNNING',
    needs_human: 'NEEDS YOUR DECISION',
    blocked: 'BLOCKED',
    reconcile: 'RECONCILE',
  })[state] ?? String(state ?? 'INSPECT').replaceAll('_', ' ').toUpperCase()
}

function card(decision, x, y, w, h, lens) {
  const whatIf = decision.bv.whatIf ?? {}
  const direct = whatIf.direct_unblocks ?? 0
  const transitive = whatIf.transitive_unblocks ?? direct
  const blockers = decision.br.blockers.length ? decision.br.blockers.join(' · ') : 'none'
  const score = decision.bv.impactScore == null ? 'unranked' : Number(decision.bv.impactScore).toFixed(3)
  const evidence = decision.flywheel.beadEvidence?.status ?? decision.flywheel.status
  const fit = decision.flywheel.capabilityFit ? `  ·  fit ${decision.flywheel.capabilityFit}` : ''
  const execution = decision.execution ?? {}
  const requiredSkills = compactList(decision.flywheel.requiredSkills)
  const matchedSkills = compactList(decision.flywheel.matchedSkills)
  const receipt = execution.receiptId ? `receipt ${execution.receiptId}` : 'no receipt'
  const run = execution.runId ? `run ${execution.runId}` : 'no run'
  const lines = lens === 'portfolio'
    ? [
        { text: `${decision.issue.id.toUpperCase()}  ·  ${decision.issue.type.toUpperCase()}`, marks: ['bold'] },
        { text: decision.issue.title, marks: ['bold'] },
        { text: `${decision.verdict.label}  ·  P${decision.issue.priority}` },
        { text: `blockers ${blockers}  ·  gates ${decision.br.gates.status}`, marks: ['italic'] },
      ]
    : lens === 'capacity'
      ? [
          { text: `${decision.issue.id.toUpperCase()}  ·  ${decision.issue.type.toUpperCase()}`, marks: ['bold'] },
          { text: decision.issue.title, marks: ['bold'] },
          { text: `Capacity fit  ${decision.flywheel.capacityFit?.status ?? 'unavailable'}  ·  ${evidence}` },
          { text: `Skills  required ${requiredSkills}  ·  matched ${matchedSkills}` },
          { text: `Receipt-visible action  ${execution.status ?? 'unavailable'}  ·  ${receipt}`, marks: ['italic'] },
          { text: `Run ${run}  ·  reconciliation ${execution.reconciliationRequired ? 'required' : 'not required'}` },
        ]
      : lens === 'learning'
        ? [
            { text: `${decision.issue.id.toUpperCase()}  ·  ${decision.issue.type.toUpperCase()}`, marks: ['bold'] },
            { text: decision.issue.title, marks: ['bold'] },
            { text: `Outcome  ${decision.outcomes.status}  ·  gates ${decision.br.gates.status}` },
            { text: `Receipt-visible action  ${execution.status ?? 'unavailable'}  ·  ${receipt}`, marks: ['italic'] },
            { text: `Skills  required ${requiredSkills}  ·  matched ${matchedSkills}` },
            { text: `Graph  ${score}  ·  changes since refresh ${decision.execution.reconciliationRequired ? 'review' : 'steady'}` },
          ]
    : [
        { text: `${decision.issue.id.toUpperCase()}  ·  ${decision.issue.type.toUpperCase()}`, marks: ['bold'] },
        { text: decision.issue.title, marks: ['bold'] },
        { text: decision.verdict.text },
        { text: `Graph  ${score}  ·  unlocks ${direct} direct / ${transitive} total`, marks: ['italic'] },
        { text: `Decision  ${operatorStateLabel(decision.operator?.state)}  ·  ${String(decision.operator?.primaryReasonCode ?? 'inspect').replaceAll('_', ' ')}` },
        { text: `BR ${decision.claimability.brReady ? 'ready' : 'not ready'}  ·  Flywheel ${evidence}${fit}  ·  gates ${decision.br.gates.status}  ·  blockers ${blockers}` },
      ]
  return { decisionId: decision.issue.id, lens, x, y, w, h, color: stateColor(decision), lines }
}

const BOARD_WIDTH = 2200
const BOARD_GAP = 360
const boards = []

function buildNowBoard() {
  const x = 40
  const y = 40
  const decisions = envelope.lenses.now.map((id) => decisionsById.get(id)).filter(Boolean)
  const cards = decisions.map((decision, index) => card(
    decision,
    x + (index % 2) * 1088,
    y + 570 + Math.floor(index / 2) * 340,
    1040,
    300,
    'now',
  ))
  const rows = Math.max(1, Math.ceil(decisions.length / 2))
  const counts = envelope.operatorQueue?.counts ?? {}
  const subtitle = `Ready ${counts.ready ?? 0} · needs setup ${counts.needs_setup ?? 0} · running ${counts.running ?? 0} · human ${counts.needs_human ?? 0} · blocked ${counts.blocked ?? 0} · reconcile ${counts.reconcile ?? 0} · unmapped BR ${envelope.operatorQueue?.unmappedBeads ?? 0}`
  return { id: 'now', title: '01  OPERATOR QUEUE', subtitle, x, y, w: BOARD_WIDTH, h: 570 + rows * 340 + 80, cards }
}

function buildCriticalBoard() {
  const x = 40 + BOARD_WIDTH + BOARD_GAP
  const y = 40
  const rankedDecisions = envelope.lenses.criticalPath.map((id) => decisionsById.get(id)).filter(Boolean)
  const columns = 3
  const criticalIds = new Set(rankedDecisions.map((decision) => decision.issue.id))
  const adjacency = new Map(rankedDecisions.map((decision) => [decision.issue.id, new Set()]))
  for (const edge of envelope.edges) {
    if (!criticalIds.has(edge.from) || !criticalIds.has(edge.to)) continue
    adjacency.get(edge.from).add(edge.to)
    adjacency.get(edge.to).add(edge.from)
  }

  // Keep connected work together on dedicated rows. This gives the dependency
  // lens short horizontal connectors instead of diagonals through other cards.
  const rank = new Map(rankedDecisions.map((decision, index) => [decision.issue.id, index]))
  const visited = new Set()
  const connectedRows = []
  const isolated = []
  for (const decision of rankedDecisions) {
    const id = decision.issue.id
    if (visited.has(id)) continue
    const component = []
    const queue = [id]
    visited.add(id)
    while (queue.length) {
      const current = queue.shift()
      component.push(current)
      for (const neighbor of adjacency.get(current)) {
        if (visited.has(neighbor)) continue
        visited.add(neighbor)
        queue.push(neighbor)
      }
    }
    component.sort((left, right) => rank.get(left) - rank.get(right))
    if (component.length === 1) isolated.push(component[0])
    else {
      for (let index = 0; index < component.length; index += columns) connectedRows.push(component.slice(index, index + columns))
    }
  }
  const rows = [...connectedRows]
  for (let index = 0; index < isolated.length; index += columns) rows.push(isolated.slice(index, index + columns))
  const decisions = rows.flat().map((id) => decisionsById.get(id))
  const gap = 32
  const cardWidth = (BOARD_WIDTH - gap * (columns - 1)) / columns
  const cards = []
  for (const [rowIndex, row] of rows.entries()) {
    for (const [columnIndex, id] of row.entries()) {
      cards.push(card(
        decisionsById.get(id),
        x + columnIndex * (cardWidth + gap),
        y + 360 + rowIndex * 330,
        cardWidth,
        294,
        'critical',
      ))
    }
  }
  const rowCount = Math.max(1, rows.length)
  return { id: 'critical', title: '02  CRITICAL PATH', subtitle: 'Collision-free dependency view · graph importance never becomes claim authority by itself', x, y, w: BOARD_WIDTH, h: 360 + rowCount * 330 + 80, cards }
}

function buildPortfolioBoard() {
  const x = 40 + (BOARD_WIDTH + BOARD_GAP) * 2
  const y = 40
  const laneDefinitions = [
    ['canonical', 'CANONICAL RUNTIME', 'Cutover gates and the path to one execution runtime'],
    ['recovery', 'RECOVERY + MEMORY', 'Crash continuity, exact resume, and retrieval quality'],
    ['governance', 'GOVERNANCE + OPERATOR CONTROL', 'Isolation, security, review, and rollout surfaces'],
    ['tools', 'TOOLS + PROTOCOLS', 'Agent interfaces, search, bindings, and frozen runtime expansion'],
    ['other', 'OTHER ACTIVE WORK', 'Active ledger items outside the primary operating tracks'],
  ]
  let nextY = y + 230
  const lanes = []
  const cards = []
  for (const [id, title, subtitle] of laneDefinitions) {
    const laneDecisions = envelope.decisions.filter((decision) => classify(decision) === id)
    if (!laneDecisions.length) continue
    laneDecisions.sort((left, right) => left.issue.priority - right.issue.priority || left.issue.id.localeCompare(right.issue.id))
    const columns = 4
    const gap = 28
    const cardWidth = (BOARD_WIDTH - gap * (columns - 1)) / columns
    const laneY = nextY
    for (const [index, decision] of laneDecisions.entries()) {
      cards.push(card(
        decision,
        x + (index % columns) * (cardWidth + gap),
        laneY + 106 + Math.floor(index / columns) * 270,
        cardWidth,
        236,
        'portfolio',
      ))
    }
    const rows = Math.ceil(laneDecisions.length / columns)
    const height = 106 + rows * 270 + 60
    lanes.push({ id, title, subtitle, x, y: laneY, w: BOARD_WIDTH, h: 84 })
    nextY += height
  }
  return { id: 'portfolio', title: '03  PORTFOLIO', subtitle: 'Every active Bead · grouped for scanning · select any card for its decision dossier', x, y, w: BOARD_WIDTH, h: nextY - y + 40, cards, lanes }
}

function buildCapacityBoard() {
  const x = 40 + (BOARD_WIDTH + BOARD_GAP) * 3
  const y = 40
  const maxCardsPerAgent = 4
  const agents = envelope.capacity?.agents ?? []
  const fallbackBeads = envelope.lenses.capacity ?? []
  const laneDefinitions = agents.length
    ? agents.map((agent) => ({
        id: agent.agentRef,
        title: agent.agentRef,
        subtitle: `Load ${compact(agent.activeAgentRuns)} · ${compact(agent.company?.activeRuns)} / ${compact(agent.company?.maxConcurrentRuns)} company runs · ${compact(agent.budgets?.companyDaily?.status)} · showing ${Math.min(maxCardsPerAgent, agent.recommendedBeads?.length ?? 0)} / ${agent.recommendedBeads?.length ?? 0}`,
        beadIds: [...(agent.recommendedBeads ?? [])]
          .sort((left, right) => (decisionsById.get(left)?.issue.priority ?? 99) - (decisionsById.get(right)?.issue.priority ?? 99))
          .slice(0, maxCardsPerAgent),
      }))
    : [{
        id: 'capacity-snapshot',
        title: envelope.capacity?.status === 'unavailable' ? 'CAPACITY SNAPSHOT UNAVAILABLE' : 'CAPACITY SNAPSHOT',
        subtitle: envelope.capacity?.reason ?? 'No admitted capacity snapshot is available yet.',
        beadIds: fallbackBeads,
      }]
  let nextY = y + 540
  const lanes = []
  const cards = []
  for (const lane of laneDefinitions) {
    const laneDecisions = lane.beadIds.map((id) => decisionsById.get(id)).filter(Boolean)
    laneDecisions.sort((left, right) => left.issue.priority - right.issue.priority || left.issue.id.localeCompare(right.issue.id))
    const columns = 4
    const gap = 28
    const cardWidth = (BOARD_WIDTH - gap * (columns - 1)) / columns
    const laneY = nextY
    for (const [index, decision] of laneDecisions.entries()) {
      cards.push(card(
        decision,
        x + (index % columns) * (cardWidth + gap),
        laneY + 106 + Math.floor(index / columns) * 270,
        cardWidth,
        236,
        'capacity',
      ))
    }
    const rows = Math.ceil(laneDecisions.length / columns)
    const height = 106 + rows * 270 + 60
    lanes.push({ id: lane.id, title: lane.title, subtitle: lane.subtitle, x, y: laneY, w: BOARD_WIDTH, h: 84 })
    nextY += height
  }
  return {
    id: 'capacity',
    title: '04  CAPACITY',
    subtitle: 'Admitted agent load · budget ceilings · receipt-visible governed action status',
    x,
    y,
    w: BOARD_WIDTH,
    h: nextY - y + 40,
    cards,
    lanes,
  }
}

function buildLearningBoard() {
  const x = 40 + (BOARD_WIDTH + BOARD_GAP) * 4
  const y = 40
  const learningEvidence = buildLearningEvidence(envelope.calibration)
  const learningIds = (envelope.lenses.learning ?? []).slice(0, 8)
  const laneDefinitions = [{
    id: 'learning-evidence',
    title: 'LEARNING EVIDENCE',
    subtitle: `${compact(learningEvidence.evidenceLevel)} · ${compact(learningEvidence.observedOutcomes)} observed / ${compact(learningEvidence.recordedDecisions)} recorded · coverage ${learningEvidence.outcomeCoverage == null ? '—' : `${Math.round(learningEvidence.outcomeCoverage * 100)}%`}`,
    beadIds: learningIds,
  }]
  let nextY = y + 540
  const lanes = []
  const cards = []
  for (const lane of laneDefinitions) {
    const laneDecisions = lane.beadIds.map((id) => decisionsById.get(id)).filter(Boolean)
    laneDecisions.sort((left, right) => left.issue.priority - right.issue.priority || left.issue.id.localeCompare(right.issue.id))
    const columns = 4
    const gap = 28
    const cardWidth = (BOARD_WIDTH - gap * (columns - 1)) / columns
    const laneY = nextY
    for (const [index, decision] of laneDecisions.entries()) {
      cards.push(card(
        decision,
        x + (index % columns) * (cardWidth + gap),
        laneY + 106 + Math.floor(index / columns) * 270,
        cardWidth,
        236,
        'learning',
      ))
    }
    const rows = Math.ceil(laneDecisions.length / columns)
    const height = 106 + rows * 270 + 60
    lanes.push({ id: lane.id, title: lane.title, subtitle: lane.subtitle, x, y: laneY, w: BOARD_WIDTH, h: 84 })
    nextY += height
  }
  return {
    id: 'learning',
    title: '05  LEARNING',
    subtitle: 'Outcome evidence · shadow-only calibration · receipt-visible review signals',
    x,
    y,
    w: BOARD_WIDTH,
    h: nextY - y + 40,
    cards,
    lanes,
  }
}

boards.push(buildNowBoard(), buildCriticalBoard(), buildPortfolioBoard(), buildCapacityBoard(), buildLearningBoard())

function cardCenter(card) {
  return { x: card.x + card.w / 2, y: card.y + card.h / 2 }
}

function segmentIntersectsRect(start, end, rect) {
  let lower = 0
  let upper = 1
  const dx = end.x - start.x
  const dy = end.y - start.y
  for (const [direction, distance] of [
    [-dx, start.x - rect.x],
    [dx, rect.x + rect.w - start.x],
    [-dy, start.y - rect.y],
    [dy, rect.y + rect.h - start.y],
  ]) {
    if (direction === 0) {
      if (distance < 0) return false
      continue
    }
    const ratio = distance / direction
    if (direction < 0) lower = Math.max(lower, ratio)
    else upper = Math.min(upper, ratio)
    if (lower > upper) return false
  }
  return true
}

function orientation(a, b, c) {
  const cross = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
  return Math.abs(cross) < 0.001 ? 0 : Math.sign(cross)
}

function pointOnSegment(a, b, point) {
  return point.x >= Math.min(a.x, b.x) && point.x <= Math.max(a.x, b.x)
    && point.y >= Math.min(a.y, b.y) && point.y <= Math.max(a.y, b.y)
}

function segmentsConflict(left, right) {
  if ([left.from, left.to].some((id) => id === right.from || id === right.to)) return true
  const a = left.start
  const b = left.end
  const c = right.start
  const d = right.end
  const abc = orientation(a, b, c)
  const abd = orientation(a, b, d)
  const cda = orientation(c, d, a)
  const cdb = orientation(c, d, b)
  if (abc !== abd && cda !== cdb) return true
  return (abc === 0 && pointOnSegment(a, b, c))
    || (abd === 0 && pointOnSegment(a, b, d))
    || (cda === 0 && pointOnSegment(c, d, a))
    || (cdb === 0 && pointOnSegment(c, d, b))
}

function collisionFreeConnectors(board, edges) {
  const cardsById = new Map(board.cards.map((item) => [item.decisionId, item]))
  const accepted = []
  for (const edge of edges) {
    const from = cardsById.get(edge.from)
    const to = cardsById.get(edge.to)
    if (!from || !to) continue
    const candidate = { ...edge, start: cardCenter(from), end: cardCenter(to) }
    const crossesCard = board.cards.some((item) => item !== from && item !== to && segmentIntersectsRect(candidate.start, candidate.end, item))
    if (crossesCard || accepted.some((connector) => segmentsConflict(candidate, connector))) continue
    accepted.push(candidate)
  }
  return accepted.map(({ start, end, ...edge }) => edge)
}

for (const board of boards) {
  // Portfolio is an overview, not a wiring diagram. Its cards and dossier keep
  // blocker truth visible; connectors belong only in the dependency lens.
  if (board.id !== 'critical') {
    board.displayEdges = []
    board.connectors = []
    continue
  }
  const visibleIds = new Set(board.cards.map((item) => item.decisionId))
  const display = new DependencyDag({
    nodes: visibleIds,
    edges: envelope.edges,
    causalTypes: ['active_prerequisite'],
  }).transitiveReduction({ visibleIds, edgeTypes: ['active_prerequisite'] })
  board.displayEdges = display.edges
  board.displayReduction = {
    ...display.metadata,
    authority: 'presentation_only',
    authoritativeEdges: envelope.edges.length,
  }
  board.connectors = collisionFreeConnectors(board, board.displayEdges)
}

function buildLearningEvidence(calibration) {
  const summary = calibration?.summary ?? null
  const recorded = summary?.recordedDecisions ?? 0
  const observed = summary?.observedOutcomes ?? 0
  const required = calibration?.minimumPromotionSample ?? null
  const outcomeCoverage = recorded > 0 ? observed / recorded : null
  const evidenceLevel = calibration?.status === 'unavailable'
    ? 'unavailable'
    : required != null && observed >= required
      ? 'promotion sample met'
      : observed > 0
        ? 'early evidence'
        : 'no observed outcomes'
  return {
    evidenceLevel,
    recordedDecisions: recorded,
    observedOutcomes: observed,
    minimumPromotionSample: required,
    outcomeCoverage,
    rankQualityPairs: calibration?.rankQualityPairs ?? [],
    recommendationRegret: {
      status: 'not_evaluable',
      reason: 'Counterfactual outcomes for unselected work are not observed; no regret score is fabricated.',
    },
    advisoryOnly: calibration?.advisoryOnly ?? true,
    changesSelectorScore: calibration?.changesSelectorScore ?? false,
  }
}

const model = {
  ...envelope,
  boards,
  consoleUrl: process.env.HSM_CONSOLE_URL ?? null,
  companyConsoleUrl: process.env.HSM_COMPANY_CONSOLE_URL ?? 'http://127.0.0.1:3050',
  companyId: process.env.HSM_COMPANY_ID ?? null,
  learning: buildLearningEvidence(envelope.calibration),
}

const payload = `
const { createShapeId } = await import('tldraw')
const model = ${JSON.stringify(model)}
const previousModel = window.__HSM_BR_BV_CONTROL_MODEL__ ?? null
window.__HSM_BR_BV_CONTROL_MODEL__ = model

const scoreContribution = (value) => {
  const number = Number(value ?? 0)
  return number > 0 ? '+' + number : String(number)
}
const scoreDetailFields = (detail) => Object.fromEntries(String(detail ?? '')
  .split(';')
  .map((entry) => entry.trim().split('='))
  .filter((parts) => parts.length === 2))
const readableStatus = (value) => String(value ?? 'unavailable').replaceAll('_', ' ')
const dollarsFromCents = (value) => {
  const cents = Number(value)
  return Number.isFinite(cents) ? '$' + (cents / 100).toFixed(2) : 'unavailable'
}
const scoreComponentLine = (component) => {
  const points = scoreContribution(component.contribution)
  const value = Number(component.value ?? 0)
  if (component.name === 'priority') return 'Task priority  ·  ' + points + ' — Priority level ' + value + ' drives this ranking.'
  if (component.name === 'urgency') return 'Deadline urgency  ·  ' + points + ' — ' + (component.contribution ? 'A near or overdue deadline raises the ranking.' : 'No immediate deadline pressure.')
  if (component.name === 'downstream_unblock') return 'Work unlocked  ·  ' + points + ' — ' + (value ? value + ' directly blocked task' + (value === 1 ? '' : 's') + ' could move next.' : 'No directly blocked tasks would move next.')
  if (component.name === 'age') return 'Time waiting  ·  ' + points + ' — ' + (component.contribution ? Math.floor(value / 24) + ' queued day' + (Math.floor(value / 24) === 1 ? '' : 's') + '.' : 'Less than one full queued day.')
  if (component.name === 'failed_attempts') return 'Previous failed runs  ·  ' + points + ' — ' + (value ? value + ' failed attempt' + (value === 1 ? '' : 's') + ' lowers the ranking.' : 'No retry penalty.')
  if (component.name === 'agent_load') return 'Current agent workload  ·  ' + points + ' — ' + (value ? value + ' active run' + (value === 1 ? '' : 's') + ' lowers the ranking.' : 'No active-run penalty.')
  if (component.name === 'capability_fit') return 'Skill match  ·  ' + points + ' — ' + (component.detail === 'exact' ? 'The agent exactly matches the required skills.' : 'The required skills are not an exact match.')
  if (component.name === 'autonomy_policy') {
    const message = component.detail === 'configured_enabled'
      ? 'Autonomous execution is enabled.'
      : component.detail === 'configured_disabled'
        ? 'Autonomous execution is disabled.'
        : 'No autonomy policy has been configured.'
    return 'Autonomous execution  ·  ' + points + ' — ' + message
  }
  if (component.name === 'company_capacity') {
    const fields = scoreDetailFields(component.detail)
    const message = fields.limit === 'unavailable'
      ? 'No company concurrency limit is configured; ' + (fields.active ?? value) + ' runs are active.'
      : (fields.active ?? value) + ' of ' + fields.limit + ' company run slots are active (' + readableStatus(fields.status) + ').'
    return 'Company run capacity  ·  ' + points + ' — ' + message
  }
  if (component.name === 'company_daily_budget_cents') {
    const fields = scoreDetailFields(component.detail)
    const message = fields.limit === 'unavailable'
      ? 'No daily company spending limit is configured; ' + dollarsFromCents(fields.used ?? value) + ' used today.'
      : dollarsFromCents(fields.used ?? value) + ' of ' + dollarsFromCents(fields.limit) + ' used today (' + readableStatus(fields.status) + ').'
    return 'Daily company budget  ·  ' + points + ' — ' + message
  }
  if (component.name === 'agent_monthly_budget_cents') {
    const fields = scoreDetailFields(component.detail)
    const message = fields.limit === 'unavailable'
      ? 'No monthly agent spending limit is configured; ' + dollarsFromCents(fields.used ?? value) + ' used this month.'
      : dollarsFromCents(fields.used ?? value) + ' of ' + dollarsFromCents(fields.limit) + ' used this month (' + readableStatus(fields.status) + ').'
    return 'Monthly agent budget  ·  ' + points + ' — ' + message
  }
  return readableStatus(component.name) + '  ·  ' + points + ' — ' + readableStatus(component.detail)
}
const operatorStateTitle = (state) => ({
  ready: 'Ready now',
  needs_setup: 'Needs setup',
  running: 'Running',
  needs_human: 'Needs your decision',
  blocked: 'Blocked',
  reconcile: 'Reconcile',
})[state] ?? readableStatus(state)
const operatorReason = (reason) => ({
  admission_checks_current: 'Dependencies, evidence, gates, capacity, and budgets are current.',
  capacity_policy_missing: 'Company concurrency and spending policy have not been confirmed.',
  autonomy_disabled: 'Autonomous execution is disabled.',
  kill_switch_active: 'The company emergency stop is active.',
  company_capacity_exhausted: 'Every configured company run slot is occupied.',
  company_daily_budget_exhausted: 'The configured daily company budget is exhausted.',
  agent_monthly_budget_exhausted: 'The selected agent monthly budget is exhausted.',
  bead_evidence_not_current: 'BR/BV evidence is missing or stale.',
  gates_not_passing: 'Required BR gates are not currently passing.',
  dependency_blocked: 'An upstream task must finish first.',
  human_approval_required: 'Company policy requires a human judgment.',
  run_active: 'A run or in-progress task already owns this work.',
  receipt_outcome_ambiguous: 'The latest governed operation needs reconciliation.',
  not_currently_recommended: 'The Flywheel does not currently recommend this task for the selected agent.',
})[reason] ?? readableStatus(reason)

const currentShapes = editor.getCurrentPageShapes()
const currentShapeIds = new Set(currentShapes.map((shape) => shape.id))

const fontStack = '"Signifier", "New York", "Iowan Old Style", "Charter", Georgia, serif'
document.documentElement.style.setProperty('--tl-font-serif', fontStack)
let fontStyle = document.getElementById('br-bv-signifier-font')
if (!fontStyle) {
  fontStyle = document.createElement('style')
  fontStyle.id = 'br-bv-signifier-font'
  document.head.appendChild(fontStyle)
}
fontStyle.textContent = '.tl-rich-text, .tl-text-content { font-family: ' + fontStack + ' !important; font-kerning: normal; font-variant-numeric: tabular-nums; }'

const mark = (type) => ({ type })
const rich = (lines) => ({
  type: 'doc',
  content: lines.filter((line) => line.text).map((line) => ({
    type: 'paragraph',
    content: [{ type: 'text', text: line.text, ...(line.marks?.length ? { marks: line.marks.map(mark) } : {}) }],
  })),
})

const box = ({ id, x, y, w, h, lines, color = 'black', fill = 'none', size = 's', dash = 'solid' }) => ({
  id: createShapeId(id), type: 'geo', x, y,
  props: {
    geo: 'rectangle', w, h, color, fill, size, dash,
    font: 'serif', align: 'start', verticalAlign: 'middle', richText: rich(lines),
  },
})

const shapes = []
const shapeDecisionIndex = new Map()
const lensShapeIds = new Map(model.boards.map((board) => [board.id, new Map()]))

for (const board of model.boards) {
  shapes.push(box({ id: 'br-bv-' + board.id + '-title', x: board.x, y: board.y, w: board.w, h: 132, fill: 'semi', size: 'l', lines: [
    { text: board.title, marks: ['bold'] },
    { text: board.subtitle, marks: ['italic'] },
  ] }))

  if (board.id === 'now') {
    const coverage = model.coverage
    shapes.push(box({ id: 'br-bv-coverage', x: board.x, y: board.y + 164, w: 700, h: 330, color: 'blue', lines: [
      { text: 'COVERAGE CONTRACT', marks: ['bold'] },
      { text: coverage.explanation },
      { text: coverage.br.active + ' active  ·  ' + coverage.br.ready + ' ready  ·  ' + coverage.br.blocked + ' blocked' },
      { text: coverage.bv.dependencyEdges + ' analyzed dependency edges  ·  hash ' + coverage.bv.dataHash, marks: ['italic'] },
      { text: 'Excluded from bv  ·  ' + (coverage.brOnly.map((item) => item.id).join(' · ') || 'none') },
      { text: 'Only in bv  ·  ' + (coverage.bvOnly.map((item) => item.id).join(' · ') || 'none') },
    ] }))
    shapes.push(box({ id: 'br-bv-freshness', x: board.x + 732, y: board.y + 164, w: 700, h: 330, color: model.freshness.drift.summary?.critical ? 'red' : model.freshness.drift.summary?.warning ? 'orange' : 'green', lines: [
      { text: 'FRESHNESS + DRIFT', marks: ['bold'] },
      { text: 'Generated  ·  ' + model.generatedAt },
      { text: 'Revision  ·  ' + model.sourceRevision },
      { text: 'bv snapshot  ·  ' + model.freshness.bvGeneratedAt },
      { text: 'Baseline age  ·  ' + Number(model.freshness.baseline.ageHours).toFixed(1) + 'h  ·  stale evidence  ·  ' + (model.freshness.staleEvidenceCount ?? 'unavailable') },
      { text: (model.freshness.drift.summary?.critical ?? 0) + ' critical  ·  ' + (model.freshness.drift.summary?.warning ?? 0) + ' warning  ·  ' + (model.freshness.drift.summary?.info ?? 0) + ' info' },
      { text: 'Flywheel  ·  ' + model.freshness.flywheel.status + (model.freshness.flywheel.reason ? ' — ' + model.freshness.flywheel.reason : ''), marks: ['italic'] },
    ] }))
    const queue = model.operatorQueue
    const queueCounts = queue?.counts ?? {}
    const queueColor = (queueCounts.reconcile ?? 0) > 0 ? 'red' : (queueCounts.needs_setup ?? 0) > 0 ? 'orange' : (queueCounts.ready ?? 0) > 0 ? 'green' : 'blue'
    shapes.push(box({ id: 'br-bv-operator-queue', x: board.x + 1464, y: board.y + 164, w: 736, h: 330, color: queueColor, lines: [
      { text: 'OPERATOR QUEUE  ·  COMPANY OS', marks: ['bold'] },
      { text: 'Ready now  ·  ' + (queueCounts.ready ?? 0) + '  ·  needs setup  ·  ' + (queueCounts.needs_setup ?? 0) },
      { text: 'Running  ·  ' + (queueCounts.running ?? 0) + '  ·  needs your decision  ·  ' + (queueCounts.needs_human ?? 0) },
      { text: 'Blocked  ·  ' + (queueCounts.blocked ?? 0) + '  ·  reconcile  ·  ' + (queueCounts.reconcile ?? 0) },
      { text: 'Executable now  ·  ' + (queue?.executableNow ?? 0) + '  ·  policy  ·  ' + (queue?.policy?.configured ? 'configured' : 'not configured') + '  ·  unmapped BR  ·  ' + (queue?.unmappedBeads ?? 0) },
      { text: queue?.authority ?? 'Company OS admission is authoritative.', marks: ['italic'] },
    ] }))
  } else if (board.id === 'capacity') {
    const capacity = model.capacity
    const capacityStatuses = [
      capacity.status,
      ...(capacity.agents ?? []).map((agent) => agent.status).filter(Boolean),
    ]
    const capacityColor = capacityStatuses.includes('unavailable')
      ? 'red'
      : capacityStatuses.includes('policy_incomplete')
        ? 'orange'
        : 'green'
    const capacityNote = capacity.reason
      ?? (capacityStatuses.includes('policy_incomplete')
        ? 'Capacity policy is incomplete; governed execution continues to fail closed.'
        : 'Capacity policy is observed and will be rechecked at execution.')
    shapes.push(box({ id: 'br-bv-capacity', x: board.x + 164, y: board.y + 164, w: 736, h: 330, color: capacityColor, lines: [
      { text: 'CAPACITY SNAPSHOT', marks: ['bold'] },
      { text: 'Status  ·  ' + capacity.status },
      { text: 'Advisory only  ·  ' + (capacity.advisoryOnly ? 'YES' : 'NO') + '  ·  rechecked at execution  ·  ' + (capacity.recheckedAtExecution ? 'YES' : 'NO') },
      { text: 'Recommended beads  ·  ' + capacity.recommendedBeads + '  ·  exact fits  ·  ' + capacity.exactCapabilityFits },
      { text: 'Agents  ·  ' + (capacity.agents?.length ?? 0) + '  ·  receipt-visible governed action status', marks: ['italic'] },
      { text: capacityNote },
    ] }))
  } else if (board.id === 'learning') {
    const learning = model.learning
    const learningColor = learning.evidenceLevel === 'promotion sample met'
      ? 'green'
      : learning.evidenceLevel === 'unavailable'
        ? 'violet'
        : 'orange'
    shapes.push(box({ id: 'br-bv-learning-summary', x: board.x + 164, y: board.y + 164, w: 736, h: 330, color: learningColor, lines: [
      { text: 'LEARNING LOOP  ·  SHADOW ONLY', marks: ['bold'] },
      { text: 'Evidence level  ·  ' + learning.evidenceLevel },
      { text: 'Observed outcomes  ·  ' + learning.observedOutcomes + '  /  ' + learning.recordedDecisions },
      { text: 'Outcome coverage  ·  ' + (learning.outcomeCoverage == null ? 'unavailable' : Math.round(learning.outcomeCoverage * 100) + '%') },
      { text: 'Promotion sample  ·  ' + (learning.minimumPromotionSample ?? '—') + '  ·  rank/quality pairs  ·  ' + (learning.rankQualityPairs?.length ?? 0) },
      { text: 'Recommendation regret  ·  ' + learning.recommendationRegret.status, marks: ['italic'] },
    ] }))
  }

  for (const lane of board.lanes ?? []) {
    shapes.push(box({ id: 'br-bv-' + board.id + '-lane-' + lane.id, x: lane.x, y: lane.y, w: lane.w, h: lane.h, fill: 'semi', lines: [
      { text: lane.title, marks: ['bold'] },
      { text: lane.subtitle, marks: ['italic'] },
    ] }))
  }

  for (const card of board.cards) {
    const safeId = card.decisionId.replace(/[^a-zA-Z0-9_-]/g, '-')
    const shapeId = createShapeId('br-bv-' + board.id + '-issue-' + safeId)
    const decision = model.decisions.find((candidate) => candidate.issue.id === card.decisionId)
    shapeDecisionIndex.set(shapeId, decision)
    lensShapeIds.get(board.id).set(card.decisionId, shapeId)
    shapes.push({
      id: shapeId, type: 'geo', x: card.x, y: card.y,
      props: {
        geo: 'rectangle', w: card.w, h: card.h, color: card.color,
        fill: 'none', size: 's', dash: 'solid', font: 'serif', align: 'start', verticalAlign: 'middle',
        richText: rich(card.lines),
      },
    })
  }
}

const managedShapeIds = new Set(shapes.map((shape) => shape.id))
const managedArrowIds = currentShapes
  .filter((shape) => shape.type === 'arrow' && shape.meta?.managedBy === 'hsm.br-bv')
  .map((shape) => shape.id)
const staleManagedShapeIds = currentShapes
  .map((shape) => shape.id)
  .filter((id) => id.startsWith('shape:br-bv-') && !managedShapeIds.has(id))

if (managedArrowIds.length) editor.deleteShapes(managedArrowIds)
if (staleManagedShapeIds.length) editor.deleteShapes(staleManagedShapeIds)

const shapesToUpdate = shapes.filter((shape) => currentShapeIds.has(shape.id))
const shapesToCreate = shapes.filter((shape) => !currentShapeIds.has(shape.id))

if (shapesToUpdate.length) editor.updateShapes(shapesToUpdate)
if (shapesToCreate.length) editor.createShapes(shapesToCreate)
const arrows = []
for (const board of model.boards) {
  const ids = lensShapeIds.get(board.id)
  for (const edge of board.connectors) {
    const from = ids.get(edge.from)
    const to = ids.get(edge.to)
    if (from && to) {
      const arrowId = helpers.createArrowBetweenShapes(from, to, {})
      editor.updateShape({ id: arrowId, type: 'arrow', meta: { managedBy: 'hsm.br-bv' } })
      arrows.push(arrowId)
    }
  }
}

const historyKey = 'hsm.br-bv.control-history.v1'
const readHistory = () => {
  try {
    const parsed = JSON.parse(localStorage.getItem(historyKey) ?? '[]')
    return Array.isArray(parsed) ? parsed.slice(0, 12) : []
  } catch {
    return []
  }
}
const historyBeforeRefresh = readHistory()
const persistedPrevious = historyBeforeRefresh.find((snapshot) => snapshot.sourceRevision !== model.sourceRevision)
  ?? historyBeforeRefresh[0]
  ?? null
const comparisonModel = previousModel ?? persistedPrevious
const previousById = new Map((comparisonModel?.decisions ?? []).map((decision) => [decision.issue.id, decision]))
const changesFor = (decision) => {
  const previous = previousById.get(decision.issue.id)
  if (!previous) return previousModel ? ['new on this refresh'] : ['first observed snapshot']
  const changes = []
  if (previous.issue.status !== decision.issue.status) changes.push('status  ' + previous.issue.status + ' → ' + decision.issue.status)
  if (previous.issue.priority !== decision.issue.priority) changes.push('priority  P' + previous.issue.priority + ' → P' + decision.issue.priority)
  if (previous.br.blockers.join('|') !== decision.br.blockers.join('|')) changes.push('blocker chain changed')
  if (previous.br.gates.status !== decision.br.gates.status) changes.push('gates  ' + previous.br.gates.status + ' → ' + decision.br.gates.status)
  if (previous.flywheel.status !== decision.flywheel.status) changes.push('Flywheel  ' + previous.flywheel.status + ' → ' + decision.flywheel.status)
  if ((previous.outbox?.status ?? null) !== (decision.outbox?.status ?? null)) changes.push('receipt/outbox state changed')
  return changes.length ? changes : ['no material change since the last refresh']
}

const changedDecisionIds = new Set(model.decisions
  .filter((decision) => !changesFor(decision).every((change) => change === 'no material change since the last refresh' || change === 'first observed snapshot'))
  .map((decision) => decision.issue.id))
const historySnapshot = {
  schema: 'hsm.br-bv.control-history.snapshot.v1',
  generatedAt: model.generatedAt,
  sourceRevision: model.sourceRevision,
  dataHash: model.coverage.bv.dataHash,
  counts: {
    active: model.coverage.br.active,
    ready: model.coverage.br.ready,
    blocked: model.coverage.br.blocked,
    changed: changedDecisionIds.size,
  },
  decisions: model.decisions.map((decision) => ({
    issue: decision.issue,
    br: { ready: decision.br.ready, blocked: decision.br.blocked, blockers: decision.br.blockers, gates: decision.br.gates },
    flywheel: { status: decision.flywheel.status },
    outbox: decision.outbox ? { operation: decision.outbox.operation, status: decision.outbox.status } : null,
  })),
}
try {
  const history = historyBeforeRefresh.filter((snapshot) => snapshot.generatedAt !== historySnapshot.generatedAt)
  localStorage.setItem(historyKey, JSON.stringify([historySnapshot, ...history].slice(0, 12)))
} catch {
  // Storage is an enhancement only; the live ledger and graph remain authoritative.
}

window.__HSM_BR_BV_CONTROL_UNSUBSCRIBE__?.()
window.__HSM_BR_BV_CONTROL_KEYS_ABORT__?.abort()
document.getElementById('hsm-control-map-nav')?.remove()
document.getElementById('hsm-control-map-dossier')?.remove()
document.getElementById('hsm-decision-inbox')?.remove()
document.getElementById('hsm-scenario-strip')?.remove()

const css = document.createElement('style')
css.textContent = \`
  #hsm-control-map-nav, #hsm-control-map-dossier, #hsm-decision-inbox, #hsm-scenario-strip { font-family: \${fontStack}; color: #211f1a; }
  #hsm-control-map-nav { position: fixed; z-index: 10000; top: 12px; left: 50%; transform: translateX(-50%); display: flex; gap: 4px; padding: 5px; border: 1px solid #b7ae9e; background: #f0eadf; box-shadow: 0 10px 30px rgba(37,32,24,.14); }
  #hsm-control-map-nav button { border: 0; background: transparent; color: #554f45; padding: 9px 14px; font: 600 13px/1 \${fontStack}; letter-spacing: .05em; cursor: pointer; }
  #hsm-control-map-nav button[data-active='true'] { background: #211f1a; color: #f0eadf; }
  #hsm-control-map-nav button:focus-visible, #hsm-control-map-dossier button:focus-visible, #hsm-decision-inbox button:focus-visible, #hsm-decision-inbox input:focus-visible { outline: 2px solid #3458a3; outline-offset: 2px; }
  #hsm-control-map-dossier { position: fixed; z-index: 9999; top: 72px; right: 18px; bottom: 18px; width: min(430px, calc(100vw - 36px)); overflow: auto; padding: 28px; border: 1px solid #b7ae9e; background: #f5efe4; box-shadow: 0 20px 60px rgba(37,32,24,.2); }
  #hsm-control-map-dossier[hidden] { display: none; }
  #hsm-control-map-dossier h1 { margin: 0 36px 8px 0; font: 700 25px/1.08 \${fontStack}; letter-spacing: -.02em; }
  #hsm-control-map-dossier h2 { margin: 25px 0 8px; padding-top: 12px; border-top: 1px solid #cfc5b5; font: 700 12px/1.2 \${fontStack}; letter-spacing: .12em; text-transform: uppercase; }
  #hsm-control-map-dossier p, #hsm-control-map-dossier li { font: 400 15px/1.42 \${fontStack}; }
  #hsm-control-map-dossier ul { margin: 8px 0; padding-left: 20px; }
  #hsm-control-map-dossier code { display: block; overflow-wrap: anywhere; padding: 10px; background: #e8dfd1; font: 12px/1.45 ui-monospace, SFMono-Regular, monospace; }
  #hsm-control-map-dossier .meta { color: #70685d; font-size: 13px; }
  #hsm-control-map-dossier .actions { display: grid; gap: 7px; margin-top: 20px; }
  #hsm-control-map-dossier .actions button { padding: 10px 12px; border: 1px solid #8e8578; background: transparent; color: #211f1a; text-align: left; font: 600 13px/1.2 \${fontStack}; cursor: pointer; }
  #hsm-control-map-dossier .actions button:first-child { background: #211f1a; color: #f5efe4; }
  #hsm-control-map-dossier .close { position: absolute; top: 18px; right: 18px; border: 0; background: transparent; font: 20px/1 \${fontStack}; cursor: pointer; }
  #hsm-decision-inbox { position: fixed; z-index: 9999; top: 72px; left: 18px; bottom: 18px; width: min(390px, calc(100vw - 36px)); overflow: auto; padding: 24px; border: 1px solid #b7ae9e; background: #f5efe4; box-shadow: 0 20px 60px rgba(37,32,24,.2); }
  #hsm-decision-inbox[hidden], #hsm-scenario-strip[hidden] { display: none; }
  #hsm-decision-inbox h1 { margin: 0 36px 5px 0; font: 700 25px/1.05 \${fontStack}; }
  #hsm-decision-inbox h2 { margin: 22px 0 8px; padding-top: 12px; border-top: 1px solid #cfc5b5; font: 700 11px/1.2 \${fontStack}; letter-spacing: .13em; text-transform: uppercase; }
  #hsm-decision-inbox .close { position: absolute; top: 18px; right: 18px; border: 0; background: transparent; font: 20px/1 \${fontStack}; cursor: pointer; }
  #hsm-decision-inbox .inbox-meta { margin: 0 0 15px; color: #70685d; font: 400 13px/1.35 \${fontStack}; }
  #hsm-decision-inbox input { box-sizing: border-box; width: 100%; padding: 11px 12px; border: 1px solid #8e8578; border-radius: 0; background: #eee6da; color: #211f1a; font: 500 15px/1.2 \${fontStack}; }
  #hsm-decision-inbox .filters { display: flex; flex-wrap: wrap; gap: 5px; margin: 10px 0 14px; }
  #hsm-decision-inbox .filters button { padding: 6px 8px; border: 1px solid #b7ae9e; background: transparent; color: #554f45; font: 600 11px/1 \${fontStack}; letter-spacing: .05em; text-transform: uppercase; cursor: pointer; }
  #hsm-decision-inbox .filters button[data-active='true'] { border-color: #211f1a; background: #211f1a; color: #f5efe4; }
  #hsm-decision-inbox .results { display: grid; gap: 1px; border-top: 1px solid #b7ae9e; }
  #hsm-decision-inbox .result { display: grid; grid-template-columns: 78px 1fr; gap: 10px; width: 100%; padding: 11px 2px; border: 0; border-bottom: 1px solid #d6cdbc; background: transparent; color: #211f1a; text-align: left; cursor: pointer; }
  #hsm-decision-inbox .result:hover { background: #eee6da; }
  #hsm-decision-inbox .result .state { font: 700 10px/1.25 ui-monospace, SFMono-Regular, monospace; letter-spacing: .05em; }
  #hsm-decision-inbox .result .title { font: 600 13px/1.25 \${fontStack}; }
  #hsm-decision-inbox .learning-grid { display: grid; grid-template-columns: 1fr 1fr; border: 1px solid #b7ae9e; }
  #hsm-decision-inbox .learning-grid div { padding: 9px; border-right: 1px solid #b7ae9e; border-bottom: 1px solid #b7ae9e; }
  #hsm-decision-inbox .learning-grid strong { display: block; font: 700 17px/1 \${fontStack}; }
  #hsm-decision-inbox .learning-grid span { color: #70685d; font: 400 11px/1.2 \${fontStack}; }
  #hsm-decision-inbox .history { margin: 0; padding: 0; list-style: none; }
  #hsm-decision-inbox .history li { padding: 7px 0; border-bottom: 1px solid #d6cdbc; font: 400 12px/1.35 \${fontStack}; }
  #hsm-scenario-strip { position: fixed; z-index: 10001; left: 18px; bottom: 18px; max-width: min(680px, calc(100vw - 36px)); padding: 13px 16px; border: 1px solid #3458a3; background: #e8e1d6; box-shadow: 0 12px 36px rgba(37,32,24,.18); font: 600 13px/1.35 \${fontStack}; }
  #hsm-scenario-strip button { margin-left: 14px; border: 0; background: transparent; color: #3458a3; font: 700 11px/1 \${fontStack}; letter-spacing: .07em; text-transform: uppercase; cursor: pointer; }
  @media (max-width: 860px) {
    #hsm-control-map-nav { max-width: calc(100vw - 20px); overflow-x: auto; }
    #hsm-control-map-nav button { padding: 9px 10px; white-space: nowrap; }
  }
\`
document.head.appendChild(css)

const nav = document.createElement('nav')
nav.id = 'hsm-control-map-nav'
nav.setAttribute('aria-label', 'Control-map lenses')
document.body.appendChild(nav)

let activeLens = 'now'
const focusLens = (lensId) => {
  const board = model.boards.find((candidate) => candidate.id === lensId)
  if (!board) return
  activeLens = lensId
  editor.selectNone()
  editor.zoomToBounds({ x: board.x - 70, y: board.y - 70, w: board.w + 140, h: board.h + 140 }, { animation: { duration: 280 } })
  for (const button of nav.querySelectorAll('button[data-lens]')) button.dataset.active = String(button.dataset.lens === lensId)
}

for (const board of model.boards) {
  const button = document.createElement('button')
  button.type = 'button'
  button.dataset.lens = board.id
  button.dataset.active = String(board.id === 'now')
  button.textContent = board.title.replace(/^\\d+\\s+/, '')
  button.addEventListener('click', () => focusLens(board.id))
  nav.appendChild(button)
}
const inboxButton = document.createElement('button')
inboxButton.type = 'button'
inboxButton.textContent = 'INBOX  ⌘K'
inboxButton.title = 'Search and reduce the decision field'
nav.appendChild(inboxButton)
const refreshButton = document.createElement('button')
refreshButton.type = 'button'
refreshButton.textContent = 'REFRESH ↗'
refreshButton.title = 'Copy the canonical refresh command'
nav.appendChild(refreshButton)

const dossier = document.createElement('aside')
dossier.id = 'hsm-control-map-dossier'
dossier.hidden = true
document.body.appendChild(dossier)

const inbox = document.createElement('aside')
inbox.id = 'hsm-decision-inbox'
inbox.hidden = true
inbox.setAttribute('aria-label', 'Decision inbox')
document.body.appendChild(inbox)

const scenarioStrip = document.createElement('div')
scenarioStrip.id = 'hsm-scenario-strip'
scenarioStrip.hidden = true
scenarioStrip.setAttribute('role', 'status')
scenarioStrip.setAttribute('aria-live', 'polite')
document.body.appendChild(scenarioStrip)

const copy = async (value, label) => {
  try {
    await navigator.clipboard.writeText(value)
    refreshButton.textContent = label
    setTimeout(() => { refreshButton.textContent = 'REFRESH ↗' }, 1300)
  } catch {
    window.prompt('Copy command', value)
  }
}
refreshButton.addEventListener('click', () => copy('bash scripts/open-br-bv-tldraw.sh', 'COPIED ✓'))

const addText = (tag, text, className) => {
  const element = document.createElement(tag)
  element.textContent = text
  if (className) element.className = className
  dossier.appendChild(element)
  return element
}
const addList = (items) => {
  const list = document.createElement('ul')
  for (const item of items.length ? items : ['none']) {
    const row = document.createElement('li')
    row.textContent = item
    list.appendChild(row)
  }
  dossier.appendChild(list)
}
const action = (label, callback, disabled = false) => {
  const button = document.createElement('button')
  button.type = 'button'
  button.textContent = label
  button.disabled = disabled
  button.addEventListener('click', callback)
  return button
}

const stateToken = (decision) => {
  if (decision.verdict.kind === 'reconcile') return 'RECONCILE'
  if (decision.issue.status === 'in_progress') return 'ACTIVE'
  if (decision.br.blocked || decision.br.blockers.length) return 'BLOCKED'
  if (decision.br.ready) return 'READY'
  return 'INSPECT'
}

const jumpToDecision = (decision) => {
  const preferredLens = lensShapeIds.get(activeLens)?.has(decision.issue.id)
    ? activeLens
    : lensShapeIds.get('critical')?.has(decision.issue.id)
      ? 'critical'
      : 'portfolio'
  focusLens(preferredLens)
  const shapeId = lensShapeIds.get(preferredLens)?.get(decision.issue.id)
  if (shapeId) editor.select(shapeId)
  renderDossier(decision)
  inbox.hidden = true
}

const showScenario = (decision) => {
  const explicit = decision.bv.whatIf?.unblocked_issue_ids ?? []
  const direct = model.decisions
    .filter((candidate) => candidate.br.blockers.includes(decision.issue.id))
    .map((candidate) => candidate.issue.id)
  const affected = [...new Set([...explicit, ...direct])].filter((id) => id !== decision.issue.id)
  const targetLens = lensShapeIds.get('critical')?.has(decision.issue.id) && affected.every((id) => lensShapeIds.get('critical')?.has(id))
    ? 'critical'
    : 'portfolio'
  focusLens(targetLens)
  const selected = [decision.issue.id, ...affected]
    .map((id) => lensShapeIds.get(targetLens)?.get(id))
    .filter(Boolean)
  if (selected.length) editor.select(...selected)
  scenarioStrip.replaceChildren()
  const summary = document.createElement('span')
  summary.textContent = 'READ-ONLY PREVIEW · ' + decision.issue.id + ' may unlock '
    + (decision.bv.whatIf?.direct_unblocks ?? direct.length) + ' direct / '
    + (decision.bv.whatIf?.transitive_unblocks ?? affected.length) + ' total · '
    + (affected.length ? affected.join(' · ') : 'no active downstream Beads identified')
  scenarioStrip.appendChild(summary)
  const clear = document.createElement('button')
  clear.type = 'button'
  clear.textContent = 'Clear preview'
  clear.addEventListener('click', () => {
    scenarioStrip.hidden = true
    editor.selectNone()
  })
  scenarioStrip.appendChild(clear)
  scenarioStrip.hidden = false
}

let inboxFilter = 'all'
let inboxQuery = ''
const inboxFilters = [
  ['all', 'All'],
  ['ready', 'Ready'],
  ['active', 'Active'],
  ['blocked', 'Blocked'],
  ['reconcile', 'Reconcile'],
  ['stale', 'Stale'],
  ['changed', 'Changed'],
]
const decisionMatches = (decision) => {
  const haystack = (decision.issue.id + ' ' + decision.issue.title + ' ' + decision.issue.labels.join(' ')).toLowerCase()
  if (inboxQuery && !haystack.includes(inboxQuery.toLowerCase())) return false
  if (inboxFilter === 'ready') return decision.br.ready
  if (inboxFilter === 'active') return decision.issue.status === 'in_progress'
  if (inboxFilter === 'blocked') return decision.br.blocked || decision.br.blockers.length > 0
  if (inboxFilter === 'reconcile') return decision.verdict.kind === 'reconcile'
  if (inboxFilter === 'stale') return decision.flywheel.beadEvidence?.status === 'stale'
  if (inboxFilter === 'changed') return changedDecisionIds.has(decision.issue.id)
  return true
}

const renderInbox = () => {
  inbox.replaceChildren()
  const close = document.createElement('button')
  close.type = 'button'
  close.className = 'close'
  close.setAttribute('aria-label', 'Close decision inbox')
  close.textContent = '×'
  close.addEventListener('click', () => { inbox.hidden = true })
  inbox.appendChild(close)
  const heading = document.createElement('h1')
  heading.textContent = 'Decision Inbox'
  inbox.appendChild(heading)
  const meta = document.createElement('p')
  meta.className = 'inbox-meta'
  meta.textContent = model.coverage.br.active + ' active · ' + model.coverage.br.ready + ' ready · '
    + model.coverage.br.blocked + ' blocked · ' + changedDecisionIds.size + ' changed'
  inbox.appendChild(meta)
  const search = document.createElement('input')
  search.type = 'search'
  search.value = inboxQuery
  search.placeholder = 'Search Bead, title, or label…'
  search.setAttribute('aria-label', 'Search decisions')
  search.addEventListener('input', () => { inboxQuery = search.value; renderInbox(); inbox.querySelector('input')?.focus() })
  inbox.appendChild(search)
  const filters = document.createElement('div')
  filters.className = 'filters'
  for (const [id, label] of inboxFilters) {
    const count = model.decisions.filter((decision) => {
      const previousFilter = inboxFilter
      inboxFilter = id
      const matches = decisionMatches(decision)
      inboxFilter = previousFilter
      return matches
    }).length
    const button = document.createElement('button')
    button.type = 'button'
    button.dataset.active = String(inboxFilter === id)
    button.textContent = label + ' ' + count
    button.addEventListener('click', () => { inboxFilter = id; renderInbox() })
    filters.appendChild(button)
  }
  inbox.appendChild(filters)
  const matching = model.decisions.filter(decisionMatches)
  const results = document.createElement('div')
  results.className = 'results'
  results.setAttribute('role', 'list')
  for (const decision of matching) {
    const button = document.createElement('button')
    button.type = 'button'
    button.className = 'result'
    button.setAttribute('role', 'listitem')
    button.setAttribute('aria-label', stateToken(decision) + ': ' + decision.issue.id + ', ' + decision.issue.title)
    const state = document.createElement('span')
    state.className = 'state'
    state.textContent = stateToken(decision)
    const title = document.createElement('span')
    title.className = 'title'
    title.textContent = decision.issue.id + ' · ' + decision.issue.title
    button.append(state, title)
    button.addEventListener('click', () => jumpToDecision(decision))
    results.appendChild(button)
  }
  if (!matching.length) {
    const empty = document.createElement('p')
    empty.className = 'inbox-meta'
    empty.textContent = 'No decisions match. Clear the query or choose another state.'
    results.appendChild(empty)
  }
  inbox.appendChild(results)

  const learningHeading = document.createElement('h2')
  learningHeading.textContent = 'Flywheel learning · shadow only'
  inbox.appendChild(learningHeading)
  const learning = document.createElement('div')
  learning.className = 'learning-grid'
  const learningCells = [
    [model.learning.evidenceLevel, 'evidence level'],
    [model.learning.observedOutcomes + ' / ' + model.learning.recordedDecisions, 'outcomes observed'],
    [model.learning.outcomeCoverage == null ? '—' : Math.round(model.learning.outcomeCoverage * 100) + '%', 'outcome coverage'],
    [model.learning.minimumPromotionSample ?? '—', 'promotion sample'],
  ]
  for (const [value, label] of learningCells) {
    const cell = document.createElement('div')
    const strong = document.createElement('strong')
    strong.textContent = String(value)
    const caption = document.createElement('span')
    caption.textContent = label
    cell.append(strong, caption)
    learning.appendChild(cell)
  }
  inbox.appendChild(learning)
  const regret = document.createElement('p')
  regret.className = 'inbox-meta'
  regret.textContent = 'Recommendation regret: not evaluable. ' + model.learning.recommendationRegret.reason
  inbox.appendChild(regret)

  const historyHeading = document.createElement('h2')
  historyHeading.textContent = 'Durable local history'
  inbox.appendChild(historyHeading)
  const history = document.createElement('ol')
  history.className = 'history'
  for (const snapshot of [historySnapshot, ...historyBeforeRefresh].slice(0, 6)) {
    const row = document.createElement('li')
    row.textContent = new Date(snapshot.generatedAt).toLocaleString() + ' · ' + snapshot.sourceRevision
      + ' · ' + snapshot.counts.active + ' active · ' + snapshot.counts.changed + ' changed'
    history.appendChild(row)
  }
  inbox.appendChild(history)
}

const openInbox = () => {
  renderInbox()
  inbox.hidden = false
  inbox.querySelector('input')?.focus()
}
inboxButton.addEventListener('click', openInbox)

const renderDossier = (decision) => {
  dossier.replaceChildren()
  dossier.hidden = false
  const close = document.createElement('button')
  close.type = 'button'
  close.className = 'close'
  close.setAttribute('aria-label', 'Close dossier')
  close.textContent = '×'
  close.addEventListener('click', () => { dossier.hidden = true; editor.selectNone() })
  dossier.appendChild(close)

  addText('h1', decision.verdict.label)
  addText('p', decision.issue.id.toUpperCase() + '  ·  P' + decision.issue.priority + '  ·  ' + decision.issue.status, 'meta')
  addText('p', decision.verdict.text)

  addText('h2', 'Why now')
  addList([
    ...(decision.bv.reasons ?? []).slice(0, 3),
    'Graph impact: ' + (decision.bv.impactScore == null ? 'unranked' : Number(decision.bv.impactScore).toFixed(3)),
    'Unlocks: ' + (decision.bv.whatIf?.direct_unblocks ?? 0) + ' direct / ' + (decision.bv.whatIf?.transitive_unblocks ?? 0) + ' total',
  ])

  addText('h2', 'What if · read-only')
  addList([
    'Preview only — this never claims, closes, reprioritizes, or writes to br.',
    'Potentially unblocked: ' + ((decision.bv.whatIf?.unblocked_issue_ids ?? []).join(' · ') || 'none identified in the current bv snapshot'),
    'Authority remains unchanged: ' + decision.claimability.authority,
  ])
  const scenarioActions = document.createElement('div')
  scenarioActions.className = 'actions'
  scenarioActions.appendChild(action('Preview graph impact', () => showScenario(decision)))
  dossier.appendChild(scenarioActions)

  const requiredSkills = Array.isArray(decision.flywheel.requiredSkills) ? decision.flywheel.requiredSkills : []
  const matchedSkills = Array.isArray(decision.flywheel.matchedSkills) ? decision.flywheel.matchedSkills : []
  addText('h2', 'Admission decision')
  addList([
    'Status: ' + operatorStateTitle(decision.operator?.state),
    'Why: ' + operatorReason(decision.operator?.primaryReasonCode),
    'Next action: ' + (decision.operator?.nextAction?.label ?? decision.verdict.label),
    'Authority: ' + (decision.operator?.authority ?? decision.claimability.authority),
  ])

  addText('h2', 'Governed action status')
  addList([
    'Execution: ' + decision.execution.status + '  ·  receipt ' + (decision.execution.receiptId ?? 'none') + '  ·  run ' + (decision.execution.runId ?? 'none'),
    'Reconciliation: ' + (decision.execution.reconciliationRequired ? 'required' : 'not required'),
    'Skills: required ' + (requiredSkills.slice(0, 3).join(' · ') || 'none') + '  ·  matched ' + (matchedSkills.slice(0, 3).join(' · ') || 'none'),
  ])

  addText('h2', 'Blockers + admission')
  addList([
    'Active blocker chain: ' + (decision.br.blockers.join(' → ') || 'none'),
    'Owner / agent: ' + (decision.issue.assignee ?? decision.flywheel.agentRef ?? 'unassigned'),
    'Claim / run: ' + (decision.outbox?.operation ? decision.outbox.operation + ' / ' + decision.outbox.status : decision.issue.status),
    'br readiness: ' + (decision.br.ready ? 'ready' : 'not ready'),
    'Flywheel: ' + decision.flywheel.status,
    'Capability fit: ' + (decision.flywheel.capabilityFit ?? 'unavailable'),
    'Authority: ' + decision.claimability.authority,
  ])

  addText('h2', 'Why this task ranks here')
  addList([
    'Recommendation score  ·  ' + (decision.flywheel.score ?? 'unavailable'),
    ...(decision.flywheel.scoreComponents ?? []).map(scoreComponentLine),
    decision.flywheel.status === 'unavailable'
      ? 'Company OS is disconnected, so no recommendation score is shown.'
      : 'Ranking only — Company OS checks authorization, capacity, budgets, dependencies, and gates before work starts.',
  ])

  addText('h2', 'Evidence + receipts')
  addList([
    'Gates: ' + decision.br.gates.status + ' (' + decision.br.gates.passed + ' pass / ' + decision.br.gates.failed + ' fail)',
    'Evidence age: ' + (decision.flywheel.beadEvidence?.expires_at ? 'expires ' + decision.flywheel.beadEvidence.expires_at : 'not available'),
    'Outbox: ' + (decision.outbox?.operation ? decision.outbox.operation + ' / ' + decision.outbox.status : 'no recorded operation'),
    'Reconciliation: ' + (decision.outbox?.status === 'reconciliation_required' ? 'required' : 'not currently required'),
  ])

  addText('h2', 'Outcome history')
  addList(decision.outcomes.status === 'observed' ? [
    'Completion: ' + (decision.outcomes.completionOutcome ?? 'pending') + '  ·  verified quality: ' + (decision.outcomes.verifiedQuality ?? 'unscored'),
    'Lead time: ' + (decision.outcomes.leadTimeHours ?? 'unavailable') + 'h  ·  latency: ' + (decision.outcomes.latencyMs ?? 'unavailable') + 'ms',
    'Cost: $' + Number(decision.outcomes.costUsd ?? 0).toFixed(2) + '  ·  gate passed: ' + (decision.outcomes.gatePassed ?? 'unobserved'),
    'Claim: ' + (decision.outcomes.claimStatus ?? 'unobserved') + '  ·  reopened: ' + decision.outcomes.reopened,
    'Downstream actually unlocked: ' + decision.outcomes.downstreamUnlocked,
  ] : [
    decision.outcomes.status === 'unavailable'
      ? 'Unavailable — connect Company OS to load receipt-backed outcome history.'
      : 'No receipt-backed outcome has been observed for this Bead in the calibration window.',
  ])

  addText('h2', 'Changed since refresh')
  addList(changesFor(decision))

  addText('h2', 'Safe handoffs')
  const actions = document.createElement('div')
  actions.className = 'actions'
  actions.appendChild(action('Copy inspection command', () => copy(decision.handoffs.inspect, 'COPIED ✓')))
  actions.appendChild(action('Copy gate evidence command', () => copy(decision.handoffs.gates, 'COPIED ✓')))
  actions.appendChild(action('Copy refresh command', () => copy('bash scripts/open-br-bv-tldraw.sh', 'COPIED ✓')))
  if (model.companyConsoleUrl) actions.appendChild(action('Open Company Console', () => window.open(model.companyConsoleUrl, '_blank', 'noopener,noreferrer')))
  const taskId = decision.flywheel.taskId
  if (taskId && model.companyId) {
    const handoffId = 'tldraw-' + model.sourceRevision + '-' + decision.issue.id
    const handoffUrl = model.companyConsoleUrl + '/workspace/issues?focus=' + encodeURIComponent(taskId)
      + '&company=' + encodeURIComponent(model.companyId)
      + '&intent=prepare-claim&bead=' + encodeURIComponent(decision.issue.id)
      + '&handoff=' + encodeURIComponent(handoffId)
    actions.appendChild(action('Prepare governed claim in Console ↗', () => window.open(handoffUrl, '_blank', 'noopener,noreferrer')))
    const claimCommand = [
      'set -euo pipefail',
      'selection=$(curl -fsS -X POST "' + (model.consoleUrl ?? '$HSM_CONSOLE_URL') + '/api/company/companies/' + model.companyId + '/flywheel/selection-decisions" -H "x-hsm-principal-token: $HSM_PRINCIPAL_TOKEN" -H "content-type: application/json" --data ' + JSON.stringify(JSON.stringify({ task_id: taskId, idempotency_key: 'tldraw-' + decision.issue.id + '-selection' })),
      'decision_id=$(printf "%s" "$selection" | jq -r .decision_id)',
      'curl -fsS -X POST "' + (model.consoleUrl ?? '$HSM_CONSOLE_URL') + '/api/company/companies/' + model.companyId + '/flywheel/selection-decisions/$decision_id/prepare-claim" -H "x-hsm-principal-token: $HSM_PRINCIPAL_TOKEN" -H "content-type: application/json" --data ' + JSON.stringify(JSON.stringify({ idempotency_key: 'tldraw-' + decision.issue.id + '-claim' })),
    ].join('\\n')
    actions.appendChild(action('Copy governed claim fallback', () => copy(claimCommand, 'COPIED ✓')))
  }
  dossier.appendChild(actions)
  addText('p', 'The canvas never writes directly to br or opens another document. Claim and close settlement remain authenticated, receipt-backed Company OS operations.', 'meta')
}

const updateSelection = () => {
  const selected = [...editor.getSelectedShapeIds()]
  const decision = selected.length === 1 ? shapeDecisionIndex.get(selected[0]) : null
  if (decision) renderDossier(decision)
}
window.__HSM_BR_BV_CONTROL_UNSUBSCRIBE__ = editor.store.listen(updateSelection, { scope: 'session' })

const keysAbort = new AbortController()
window.__HSM_BR_BV_CONTROL_KEYS_ABORT__ = keysAbort
document.addEventListener('keydown', (event) => {
  const typing = ['INPUT', 'TEXTAREA'].includes(document.activeElement?.tagName)
  if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
    event.preventDefault()
    inbox.hidden ? openInbox() : (inbox.hidden = true)
    return
  }
  if (event.key === 'Escape') {
    inbox.hidden = true
    dossier.hidden = true
    scenarioStrip.hidden = true
    editor.selectNone()
    return
  }
  if (typing) return
  if (event.key === '/') {
    event.preventDefault()
    openInbox()
    return
  }
  if (event.key === '1') focusLens('now')
  if (event.key === '2') focusLens('critical')
  if (event.key === '3') focusLens('portfolio')
  if (event.key === '4') focusLens('capacity')
  if (event.key === '5') focusLens('learning')
}, { signal: keysAbort.signal })

focusLens('now')
const firstNow = model.lenses.now[0] ? lensShapeIds.get('now').get(model.lenses.now[0]) : null
if (firstNow) {
  editor.select(firstNow)
  renderDossier(shapeDecisionIndex.get(firstNow))
}

const lintResult = helpers.getLints()
const signifierLoaded = document.fonts?.check('16px "Signifier"') ?? false
return {
  schema: model.schema,
  lenses: model.boards.map((board) => ({ id: board.id, cards: board.cards.length })),
  renderedActive: lensShapeIds.get('portfolio').size,
  expectedActive: model.coverage.br.active,
  createdArrows: arrows.length,
  totalShapes: editor.getCurrentPageShapeIds().size,
  lintCount: lintResult.lints.length,
  signifierLoaded,
  dossierOpen: !dossier.hidden,
  decisionInbox: true,
  historySnapshots: readHistory().length,
  learningEvidence: model.learning.evidenceLevel,
  coverage: model.coverage.explanation,
  calibrationStatus: model.calibration.status,
}
`

process.stdout.write(payload)
