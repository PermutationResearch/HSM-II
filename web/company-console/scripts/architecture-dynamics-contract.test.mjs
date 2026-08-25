import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

const graph = readFileSync(new URL('../architecture/graph.ts', import.meta.url), 'utf8')
const types = readFileSync(new URL('../architecture/core/types.ts', import.meta.url), 'utf8')
const map = readFileSync(new URL('../architecture/components/ArchitectureMap.tsx', import.meta.url), 'utf8')
const panels = readFileSync(new URL('../architecture/components/SidePanels.tsx', import.meta.url), 'utf8')
const canvas = readFileSync(new URL('../architecture/components/IsoCanvas.tsx', import.meta.url), 'utf8')
const resilience = readFileSync(new URL('../../../src/company_os/company_resilience.rs', import.meta.url), 'utf8')
const resilienceCommands = readFileSync(new URL('../../../src/company_os/company_resilience/commands.rs', import.meta.url), 'utf8')
const resilienceRecords = readFileSync(new URL('../../../src/company_os/company_resilience/records.rs', import.meta.url), 'utf8')
const resilienceThresholds = readFileSync(new URL('../../../src/company_os/company_resilience/thresholds.rs', import.meta.url), 'utf8')
const resilienceDurable = readFileSync(new URL('../../../src/company_os/company_resilience/durable.rs', import.meta.url), 'utf8')
const resilienceMigration = readFileSync(new URL('../../../migrations/20260823031000__resilience_evidence_control_and_output_lineage.sql', import.meta.url), 'utf8')
const boundedResponseMigration = readFileSync(new URL('../../../migrations/20260823033000__bounded_resilience_response_policies.sql', import.meta.url), 'utf8')
const outputLineage = readFileSync(new URL('../../../src/company_os/company_resilience/producers/output_lineage.rs', import.meta.url), 'utf8')

const EXPECTED_LENSES = [
  'state',
  'forcing',
  'feedback',
  'attractor',
  'homeostasis',
  'carrying-capacity',
  'overshoot',
  'phase-transition',
  'tipping-point',
  'trophic-chain',
  'collapse',
]

test('architecture map exposes the complete organizational dynamics vocabulary', () => {
  for (const id of EXPECTED_LENSES) {
    assert.match(graph, new RegExp(`id: '${id.replaceAll('-', '\\-')}'`))
  }
  assert.match(graph, /export const DYNAMICS_LENSES: ArchDynamicsLens\[\]/)
  assert.match(graph, /dynamics: DYNAMICS_LENSES/)
})

test('every dynamics lens is evidence-backed and references only mapped paths', () => {
  assert.match(types, /export type ArchDynamicsStatus = 'implemented' \| 'partial' \| 'gap'/)
  assert.match(types, /export type ArchDynamicsLens = \{/)
  for (const field of ['definition', 'assessment', 'gap', 'nodeIds', 'edgeIds', 'files']) {
    assert.match(types, new RegExp(`${field}:`))
  }
  assert.match(map, /dynamics: readonly ArchDynamicsLens\[\]/)
  assert.match(panels, /System dynamics/)
  assert.match(canvas, /activeLens/)
})

test('dynamics lenses reference existing authored nodes and edges', () => {
  const seeds = graph.slice(graph.indexOf('const SEEDS:'), graph.indexOf('/* ------------------------------------------------------------------ edges */'))
  const edges = graph.slice(graph.indexOf('export const EDGES:'), graph.indexOf('/* ------------------------------------------------------------------ flows */'))
  const lenses = graph.slice(graph.indexOf('export const DYNAMICS_LENSES:'), graph.indexOf('export const INTRO'))
  const nodeIds = new Set([...seeds.matchAll(/\bid: '([^']+)'/g)].map((match) => match[1]))
  const edgeIds = new Set([...edges.matchAll(/\bid: '([^']+)'/g)].map((match) => match[1]))
  const lensReferences = [...lenses.matchAll(
    /id: '([^']+)'[\s\S]*?nodeIds: \[([^\]]+)\],[\s\S]*?edgeIds: \[([^\]]+)\],/g,
  )]

  assert.equal(lensReferences.length, EXPECTED_LENSES.length)
  for (const [, lensId, rawNodes, rawEdges] of lensReferences) {
    const referencedNodes = [...rawNodes.matchAll(/'([^']+)'/g)].map((match) => match[1])
    const referencedEdges = [...rawEdges.matchAll(/'([^']+)'/g)].map((match) => match[1])
    assert.ok(referencedNodes.length > 0, `${lensId} must identify affected modules`)
    assert.ok(referencedNodes.every((id) => nodeIds.has(id)), `${lensId} has an unknown node`)
    assert.ok(referencedEdges.every((id) => edgeIds.has(id)), `${lensId} has an unknown edge`)
  }
})

test('the map names the advisory resilience implementation without granting it authority', () => {
  assert.match(graph, /id: 'collapse',[\s\S]*?status: 'partial'/)
  assert.match(graph, /src\/company_os\/company_resilience\.rs/)
  const resilienceReadModel = `${resilience}\n${resilienceThresholds}`
  for (const contract of [
    'company_resilience_snapshot.v1',
    'company_state_snapshot_envelope.v1',
    'company_control_proposals.v1',
    'company_capacity_vector.v1',
    'company_threshold_registry.v1',
    'company_resource_lineage.v1',
  ]) {
    assert.match(resilienceReadModel, new RegExp(contract.replaceAll('.', '\\.')))
  }
  assert.match(resilience, /begin_read_only_tenant_transaction/)
  assert.match(resilience, /"advisoryOnly":true/)
  assert.match(resilience, /"changesAdmission":false/)
  assert.doesNotMatch(resilience, /routing::post/)
  for (const contract of [
    'company_provider_observation_snapshot.v1',
    'company_threshold_crossing_history.v1',
    'company_resilience_response_lifecycles.v1',
    'company_output_resource_value_attribution.v1',
  ]) {
    assert.match(resilienceRecords, new RegExp(contract.replaceAll('.', '\\.')))
  }
  assert.match(resilienceDurable, /company_resilience_episode_history\.v1/)
  assert.match(resilienceCommands, /routing::post/)
  assert.match(resilienceCommands, /executionAuthorityCreated/)
  assert.match(resilienceMigration, /execution_mode TEXT NOT NULL DEFAULT 'record_only'/)
  assert.match(boundedResponseMigration, /company_resilience_response_policies/)
  assert.match(boundedResponseMigration, /execution_authority_created=false/)
  assert.match(boundedResponseMigration, /operator_alert_created/)
  assert.match(outputLineage, /company_workflow_frames/)
  assert.match(outputLineage, /company_output_resource_attributions/)
  assert.match(outputLineage, /sourceLedgersRemainAuthoritative/)
  assert.doesNotMatch(resilienceCommands, /INSERT INTO (tasks|agent_runs|runtime_policy_versions|company_recovery_execution_outbox)/)
})
