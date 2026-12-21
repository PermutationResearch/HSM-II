import test from 'node:test';
import assert from 'node:assert/strict';
import { generateKeyPairSync, sign } from 'node:crypto';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DEFAULT_LIMITS } from '../experiments/anchoring/protocol.mjs';
import { hash, prepareReplay } from '../experiments/anchoring/replay.mjs';
import { executeApproved, signingMessage, stageSubmission } from '../experiments/anchoring/executor-store.mjs';

function setup(t) {
  const directory = mkdtempSync(join(tmpdir(), 'anchor-executor-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  // Software keys are test doubles; these tests do not certify Touch ID or OS isolation.
  const { publicKey: key, privateKey } = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  const publicKey = key.export({ type: 'spki', format: 'pem' }), runtimeHash = 'test-installed-runtime';
  const pin = model => ({ provider: 'test', model, revision: '1', pricing_version: 'test', settings: {} });
  const generator = pin('answer'), grader = pin('judge'), profiles = [{ pin: generator }, { pin: grader }];
  const tool = { name: 'read_fact', args: {}, payload: { asset: 'BTC' } };
  const args = '{}', body = JSON.stringify(tool.payload), sha256 = hash(tool.name + '\n' + args + '\n' + body);
  const evidence = { id: 'ev_' + sha256.slice(0, 16), sha256, tool: tool.name, args, body };
  const fixture = (id, control) => {
    const source_rows = [{ i: 0, kind: 'user', text: 'Show it' }, { i: 1, kind: 'tool', text: JSON.stringify(tool) },
      { i: 2, kind: 'talk', text: 'The recorded asset.' }, { i: 3, kind: 'user', text: 'Which asset?' },
      { i: 4, kind: 'talk', text: 'Excluded original answer.' },
      ...control ? [] : [{ i: 5, kind: 'user', text: 'Discuss another topic' }, { i: 6, kind: 'talk', text: 'A separate topic.' }]];
    return { ...prepareReplay(source_rows, 3), id, source_thread_id: id, source_rows,
      frozen_evidence: [evidence], reference_gaps: [],
      review: { origin_confirmed: true, semantic_leaks_reviewed: true, unrelated_suffix_confirmed: true },
      checks: [{ id: 'asset', evidence_id: evidence.id, path: ['asset'], unit: '', tolerance: 0 }],
      criteria_author: 'test-agent', criteria: ['State the recorded asset.'] };
  };
  const bundle = { schema: 'anchoring-qualification/v1', protocol: {
    limits: { ...DEFAULT_LIMITS, min_comparisons: 2, min_controls: 2, bootstrap_samples: 100 },
    stop_rule: 'fixed_sample_no_peeking', budget: { max_total_tokens: 10000, max_total_cost_usd: 1 },
    generator, grader, prompt: { version: '1', text: 'Answer from evidence' },
    grader_prompt: { version: '1', text: 'Check evidence' }, ruleset_version: '1',
    grading: { criteria_author: 'test-agent', criteria: ['No unsupported claims.'] },
  }, source: { git_head: 'test', snapshot_sha256: 'test', node: process.version, files: [{ path: 'test', sha256: 'test' }] },
  cases: [fixture('a', false), fixture('b', false), fixture('c', true), fixture('d', true)] };
  const paths = ['protocol.stop_rule', 'protocol.budget', 'protocol.prompt', 'protocol.grader_prompt',
    'protocol.generator', 'protocol.grader', 'protocol.grading', ...Object.keys(bundle.protocol.limits).map(k => 'protocol.limits.' + k),
    ...bundle.cases.flatMap(c => ['cases.' + c.id + '.checks', 'cases.' + c.id + '.criteria'])];
  bundle.authorship = Object.fromEntries(paths.map(path => [path, { author: 'test-agent', authored_at: '2026-11-17T00:00:00Z' }]));
  const submission = { experiment_id: 'experiment-one', bundle };
  const context = { directory, profiles, runtimeHash, publicKey };
  const stage = s => stageSubmission({ ...context, submission: s });
  const signature = record => sign('sha256', Buffer.from(signingMessage(record)), privateKey).toString('base64');
  return { ...context, submission, stage, signature };
}

test('attack 1: forged adoption JSON cannot start an executor call', async t => {
  const f = setup(t), record = f.stage(f.submission);
  let calls = 0;
  await assert.rejects(executeApproved({ ...f, record, signature: Buffer.from(JSON.stringify({ decision: 'adopted' })).toString('base64'),
    execute: async () => { calls++; } }), /signature verification/);
  assert.equal(calls, 0);
  assert.equal(existsSync(join(f.directory, 'runs', record.experiment_id)), false);
});

test('attack 2: changed thresholds, authors or pinned keys invalidate the signature', async t => {
  const f = setup(t), original = f.stage(f.submission), signature = f.signature(original);
  for (const change of [r => { r.bundle.protocol.limits.min_cost_saving = 0.01; },
    r => { r.bundle.authorship['protocol.stop_rule'].author = 'forged-owner'; }]) {
    const record = structuredClone(original); change(record); record.bundle_sha256 = hash(record.bundle);
    await assert.rejects(executeApproved({ ...f, record, signature, execute: async () => assert.fail('Model called') }), /signature verification/);
  }
  const other = generateKeyPairSync('ec', { namedCurve: 'prime256v1' }).publicKey.export({ type: 'spki', format: 'pem' });
  await assert.rejects(executeApproved({ ...f, record: original, signature, publicKey: other,
    execute: async () => assert.fail('Model called') }), /key or executor/);
  await assert.rejects(executeApproved({ ...f, record: original, signature, runtimeHash: 'changed-installed-provider',
    execute: async () => assert.fail('Model called') }), /key or executor/);
});

test('attack 3: submitted adapters and commands cannot execute as the protected user', t => {
  const f = setup(t), adapter = structuredClone(f.submission);
  adapter.bundle.adapter = { file: '/tmp/agent-code.mjs', sha256: 'agent-controlled' };
  assert.throws(() => f.stage(adapter), /executable adapters are forbidden/);
  const command = structuredClone(f.submission);
  command.bundle.protocol.generator.settings.command = ['/bin/sh', '-c', 'false'];
  assert.throws(() => f.stage(command), /installed provider profile|provider commands/);
  const missingAuthor = structuredClone(f.submission);
  delete missingAuthor.bundle.authorship['protocol.stop_rule'];
  assert.throws(() => f.stage(missingAuthor), /Declared author/);
});

test('attack 4: experiment IDs remain consumed after failure and cannot be replayed', async t => {
  const f = setup(t), record = f.stage(f.submission), signature = f.signature(record);
  let calls = 0;
  const execute = async () => {
    const reservation = JSON.parse(readFileSync(join(f.directory, 'runs', record.experiment_id, 'reservation.json')));
    assert.equal(reservation.bundle_sha256, hash(record.bundle), 'Reservation must exist before the first call');
    calls++;
    throw Error('Simulated provider interruption');
  };
  await assert.rejects(executeApproved({ ...f, record, signature, execute }), /provider interruption/);
  await assert.rejects(executeApproved({ ...f, record, signature, execute }), /EEXIST/);
  assert.equal(calls, 1);
  assert.equal(existsSync(join(f.directory, 'runs', record.experiment_id, 'failure.json')), true);
  assert.throws(() => f.stage(f.submission), /EEXIST/);
});
