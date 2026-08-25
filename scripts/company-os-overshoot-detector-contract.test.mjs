import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')

test('detector definitions are independently approved, exact, and append-only', () => {
  const migration = read('migrations/20260824020000__governed_overshoot_detector_policies.sql')
  assert.match(migration, /activate_overshoot_detector_policy/)
  assert.match(migration, /company_overshoot_detector_policy_approval\.v1/)
  assert.match(migration, /approval\.decided_by=approval\.requested_by/)
  assert.match(migration, /approval payload does not bind the exact overshoot detector policy/)
  assert.match(migration, /company_overshoot_detector_policy_append_only/)
  assert.match(migration, /missing_evidence_behavior='do_not_open'/)
})

test('supervised evaluation has evidence-recording authority only', () => {
  const detector = read('src/company_os/company_resilience/detector.rs')
  const implementation = detector.split('#[cfg(test)]')[0]
  assert.match(implementation, /company_record_resilience_episode_transition\([\s\S]*?'observe'/)
  assert.match(implementation, /"canConfirmEpisode":false/)
  assert.match(implementation, /"changesExecution":false/)
  assert.match(implementation, /supervised_periodic_observation_can_miss_between_tick_excursions/)
  assert.doesNotMatch(implementation, /(?:INSERT INTO|UPDATE|DELETE FROM)\s+(?:tasks|agent_runs|spend_events|runtime_policy_versions|company_recovery_execution_outbox|company_autonomy_policies)/i)
})

test('persistence, freshness, cooldown, deduplication, and resolution evidence are explicit', () => {
  const detector = read('src/company_os/company_resilience/detector.rs')
  for (const contract of [
    'persistence_seconds',
    'sample_interval_seconds',
    'freshness_seconds',
    'cooldown_seconds',
    'max_open_episodes',
    'condition_met_since',
    'resolutionConditions',
  ]) {
    assert.match(detector, new RegExp(contract))
  }
  assert.match(detector, /status IN \('observed','confirmed'\)/)
})

test('the automation worker and resilience read model expose the detector', () => {
  const producers = read('src/company_os/company_resilience/producers.rs')
  const automation = read('src/company_os/http_ops.rs')
  const resilience = read('src/company_os/company_resilience.rs')
  assert.match(producers, /reconcile_overshoot_observations/)
  assert.match(automation, /automation_tick[\s\S]*reconcile_overshoot_observations/)
  assert.match(resilience, /"overshootDetectors":records::overshoot_detectors/)
})
