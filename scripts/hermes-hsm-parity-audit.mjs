#!/usr/bin/env node

import assert from 'node:assert/strict';
import { access, readFile } from 'node:fs/promises';
import { resolve } from 'node:path';

const ROOT = resolve(import.meta.dirname, '..');
const ledger = JSON.parse(await readFile(resolve(ROOT, 'config/hermes-hsm-parity.v1.json'), 'utf8'));

assert.equal(ledger.schema, 'hsm.hermes_parity.v1');
assert.ok(Array.isArray(ledger.status_levels) && ledger.status_levels.length > 0);
assert.ok(Array.isArray(ledger.capabilities) && ledger.capabilities.length > 0);
const ids = new Set();
for (const capability of ledger.capabilities) {
  assert.ok(capability.capability_id && !ids.has(capability.capability_id), `duplicate capability ${capability.capability_id}`);
  ids.add(capability.capability_id);
  assert.ok(ledger.status_levels.includes(capability.status), `invalid status for ${capability.capability_id}`);
  assert.ok(capability.implementation_refs.length > 0, `${capability.capability_id} has no implementation refs`);
  assert.ok(capability.proof_refs.length > 0, `${capability.capability_id} has no proof refs`);
  for (const path of [...capability.implementation_refs, ...capability.proof_refs]) await access(resolve(ROOT, path));
  if (['e2e_proven', 'production_observed'].includes(capability.status)) {
    assert.equal(capability.blockers.length, 0, `${capability.capability_id} cannot be ${capability.status} with blockers`);
  }
}
for (const required of ['cli', 'sessions', 'providers', 'scheduling', 'sandboxing', 'media', 'voice', 'browser', 'tools', 'gateway', 'skills']) {
  assert.ok(ledger.capabilities.some((entry) => entry.domain === required), `missing parity domain ${required}`);
}
console.log(JSON.stringify({ capabilities: ledger.capabilities.length, domains: new Set(ledger.capabilities.map((entry) => entry.domain)).size, verdict: 'ledger_valid' }));
