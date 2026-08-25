import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')

test('measurable attractor definitions are bounded and catalog-backed', () => {
  const definitions = read('src/company_os/company_resilience/definitions.rs')
  assert.match(definitions, /company_attractor_definition\.v2/)
  assert.match(definitions, /MEASURABLE_ATTRACTOR_METRICS/)
  assert.match(definitions, /sample_interval_seconds/)
  assert.match(definitions, /convergence_window_seconds/)
  assert.match(definitions, /stability_window_seconds/)
  assert.match(definitions, /windows exceed the 10000-sample analytical bound/)
})

test('attractor measurements are append-only advisory evidence', () => {
  const migration = read('migrations/20260824010000__automatic_attractor_dynamics.sql')
  assert.match(migration, /CREATE TABLE public\.company_attractor_measurements/)
  assert.match(migration, /company_attractor_measurements_append_only/)
  assert.match(migration, /FORCE ROW LEVEL SECURITY/)
  assert.match(migration, /GRANT SELECT ON public\.company_attractor_measurements TO hsm_company_readonly/)
  assert.match(migration, /NOT COALESCE\(\(payload->>'changesExecution'\)::boolean,true\)/)
  assert.match(migration, /NOT COALESCE\(\(payload->>'opensEpisode'\)::boolean,true\)/)
})

test('the supervised sampler is wired without creating control authority', () => {
  const attractor = read('src/company_os/company_resilience/attractor.rs')
  const producers = read('src/company_os/company_resilience/producers.rs')
  const automation = read('src/company_os/http_ops.rs')
  assert.match(attractor, /pub\(crate\) async fn reconcile_measurements/)
  assert.match(attractor, /"advisoryOnly":true/)
  assert.match(attractor, /"opensEpisode":false/)
  assert.match(attractor, /"changesExecution":false/)
  assert.match(attractor, /historicalRowsNeverSubstituteForCurrentDefinition/)
  assert.match(attractor, /maximumAgeSeconds/)
  assert.match(attractor, /"stale"/)
  assert.match(producers, /reconcile_attractor_measurements/)
  assert.match(automation, /automation_tick[\s\S]*reconcile_attractor_measurements/)
})

test('the architecture map reports measured attractors and the sampling boundary', () => {
  const graph = read('web/company-console/architecture/graph.ts')
  const attractorLens = graph.slice(graph.indexOf("id: 'attractor'"), graph.indexOf("id: 'homeostasis'"))
  assert.match(attractorLens, /status: 'implemented'/)
  assert.match(attractorLens, /convergence-velocity and stability measurements/)
  assert.match(attractorLens, /between-tick excursions can be missed/)
})
