import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync, mkdirSync, writeFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {workspaceCodeVersion, workspaceSettings} from '../research/runtime-identity.mjs';
import {createLearning} from '../../research/learning/index.mjs';

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'research-runtime-'));
  t.after(() => rmSync(root, {recursive: true, force: true}));
  const hostRoot = join(root, 'host'), packageRoot = join(root, 'package');
  mkdirSync(join(hostRoot, 'research', 'nested'), {recursive: true});
  mkdirSync(join(hostRoot, 'tests')); mkdirSync(join(packageRoot, 'core'), {recursive: true});
  writeFileSync(join(hostRoot, 'research-jobs.mjs'), 'export const retain = true;');
  writeFileSync(join(hostRoot, 'research', 'context.mjs'), 'export const context = 1;');
  writeFileSync(join(hostRoot, 'research', 'nested', 'adapter.py'), 'value = 1');
  writeFileSync(join(packageRoot, 'core', 'agent.mjs'), 'export const agent = 1;');
  return {root, hostRoot, packageRoot, env: {}, nodeVersion: 'fixture-node'};
}

test('host context and adapter edits change identity even when the package is unchanged', t => {
  const f = fixture(t), original = workspaceCodeVersion(f);
  assert.equal(original.host.files, 3);
  writeFileSync(join(f.hostRoot, 'notes.md'), 'not runtime');
  writeFileSync(join(f.hostRoot, 'tests', 'fixture.mjs'), 'not runtime');
  assert.deepEqual(workspaceCodeVersion(f), original);
  for (const path of ['research/context.mjs', 'research-jobs.mjs', 'research/nested/adapter.py']) {
    writeFileSync(join(f.hostRoot, path), 'changed runtime bytes');
    const changed = workspaceCodeVersion(f);
    assert.equal(changed.tree_sha256, original.tree_sha256, 'the package fingerprint cannot detect this edit');
    assert.notEqual(changed.host.tree_sha256, original.host.tree_sha256, path);
  }
});

test('identity records effective context settings and Node without copying credentials', () => {
  assert.deepEqual(workspaceSettings({}, 'node-a'), {node_version: 'node-a', episode_context_mode:'automatic', turn_budget_ms: 60000, memory_wait_ms: 25000, handoff_fraction: 0.6, handoff_tokens: 150000});
  const env = {RESEARCH_TURN_BUDGET_MS: '0', RESEARCH_MEMORY_WAIT_MS: '320', RESEARCH_HANDOFF_FRACTION: '0.4', RESEARCH_HANDOFF_TOKENS: '12000', RESEARCH_SENTINEL_API_KEY: 'private-fixture'};
  const settings = workspaceSettings(env, 'node-b');
  assert.deepEqual(settings, {node_version: 'node-b', episode_context_mode:'automatic', turn_budget_ms: 0, memory_wait_ms: 320, handoff_fraction: 0.4, handoff_tokens: 12000});
  assert.ok(!JSON.stringify(settings).includes('private-fixture'));
});

test('the host-supplied identity survives the learning layer and trace reopening', t => {
  const f = fixture(t), code = workspaceCodeVersion(f), home = join(f.root, 'home');
  let learning = createLearning({home, code});
  const trace = learning.traces.begin({question: 'Explain the recorded observation.'});
  trace.end({answer: 'The observation is retained.'}); learning.close();
  learning = createLearning({home, code});
  try {assert.deepEqual(learning.traces.get(trace.id).code, code);} finally {learning.close();}
});

test('episode mode is an explicit identity factor and invalid settings are refused',()=>{
 const baseline=workspaceSettings({}),lookup=workspaceSettings({RESEARCH_EPISODE_CONTEXT_MODE:'lookup'});
 assert.deepEqual({...lookup,episode_context_mode:'automatic'},baseline);
 assert.equal(lookup.episode_context_mode,'lookup');
 assert.throws(()=>workspaceSettings({RESEARCH_EPISODE_CONTEXT_MODE:'typo'}),/automatic or lookup/);
});
