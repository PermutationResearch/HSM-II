import assert from 'node:assert/strict';
import test from 'node:test';

import {
  KernelJudgeClient,
  OpenJevKernelJudgeAdapter,
  PinnedKernelJudgeAdapter,
  classifyUnexpectedKernelStop,
  judgeAllowDeny,
  type KernelJudgeAdapter,
  type KernelJudgeReceipt,
  type KernelJudgeRequest,
} from './kernel-judge.js';

test('pinned judge produces a typed binary decision and caller-supplied probability', async () => {
  const judge = new KernelJudgeClient([new PinnedKernelJudgeAdapter()]);
  const decision = await judgeAllowDeny(
    judge,
    { tool: 'read', effect: 'read_only' },
    'May this advisory route continue?',
    { choice: 'allow', reasonCode: 'read_only_rule', probability: 0.8 },
  );

  assert.equal(decision.advisory, true);
  assert.equal(decision.disposition, 'allow');
  assert.equal(decision.probability, 0.8);
  assert.equal(decision.judge.confidence, 0.8);
  assert.equal(decision.judge.probabilities.allow, 0.8);
  assert.ok(Math.abs(decision.judge.probabilities.deny - 0.2) < 1e-12);
  assert.equal(decision.judge.provider, 'pinned');
  assert.equal(decision.judge.model, 'pinned:read_only_rule');
  assert.equal(decision.judge.fallback, true);
  assert.match(decision.judge.stateDigest, /^[a-f0-9]{64}$/);
});

test('a failed optional adapter falls through to the host-owned pinned fallback', async () => {
  const unavailable: KernelJudgeAdapter = {
    provider: 'openjev',
    async judge<TChoice extends string>(
      _request: KernelJudgeRequest<TChoice>,
    ): Promise<KernelJudgeReceipt<TChoice>> {
      throw new Error('offline');
    },
  };
  const judge = new KernelJudgeClient([unavailable, new PinnedKernelJudgeAdapter()]);
  const result = await judge.judge({
    state: { work: 'route' },
    instructions: 'Choose one route.',
    choices: { cheap: 'Stay on the pinned path.', frontier: 'Escalate to a model.' },
    fallback: { choice: 'cheap', reasonCode: 'cheap_path_default' },
  });

  assert.equal(result.provider, 'pinned');
  assert.equal(result.choice, 'cheap');
  assert.deepEqual(result.probabilities, { cheap: 1, frontier: 0 });
});

test('a manually composed client still appends the host-owned pinned fallback', async () => {
  const unavailable: KernelJudgeAdapter = {
    provider: 'openjev',
    async judge<TChoice extends string>(
      _request: KernelJudgeRequest<TChoice>,
    ): Promise<KernelJudgeReceipt<TChoice>> {
      throw new Error('offline');
    },
  };
  const judge = new KernelJudgeClient([unavailable]);
  const result = await judge.judge({
    state: { work: 'route' },
    instructions: 'Choose one route.',
    choices: { cheap: 'Stay on the pinned path.', frontier: 'Escalate to a model.' },
    fallback: { choice: 'cheap', reasonCode: 'cheap_path_default' },
  });

  assert.equal(result.provider, 'pinned');
  assert.equal(result.choice, 'cheap');
});

test('Open JEV adapter consumes the bounded protocol rather than LLM-generated JSON', async () => {
  let received: unknown;
  const fetcher: typeof fetch = async (_input, init) => {
    received = JSON.parse(String(init?.body));
    return new Response(JSON.stringify({
      results: [{
        id: 'judge',
        type: 'choice',
        choice: 'deny',
        probabilities: { allow: 0.25, deny: 0.75 },
      }],
      model_revision: 'local-openjev-test',
    }), { status: 200, headers: { 'content-type': 'application/json' } });
  };
  const judge = new KernelJudgeClient([
    new OpenJevKernelJudgeAdapter('http://127.0.0.1:8766', 2_000, fetcher),
    new PinnedKernelJudgeAdapter(),
  ]);
  const result = await judge.judge({
    state: { command: 'rm -rf example' },
    instructions: 'Choose allow or deny.',
    choices: { allow: 'The request is admitted.', deny: 'The request is refused.' },
    fallback: { choice: 'deny', reasonCode: 'safe_default' },
  });

  assert.equal(result.provider, 'openjev');
  assert.equal(result.choice, 'deny');
  assert.equal(result.confidence, 0.75);
  assert.deepEqual(received, {
    state: '{"command":"rm -rf example"}',
    questions: [{
      id: 'judge',
      type: 'choice',
      question: 'Choose allow or deny.',
      options: [
        { id: 'allow', description: 'The request is admitted.' },
        { id: 'deny', description: 'The request is refused.' },
      ],
    }],
  });
});

test('unexpected-stop classification preserves the harness reconciliation route', async () => {
  const judge = new KernelJudgeClient([new PinnedKernelJudgeAdapter()]);
  const stop = await classifyUnexpectedKernelStop(judge, {
    kernel: 'javascript',
    reasonCode: 'host_eof',
  });

  assert.equal(stop.judge.choice, 'unexpected_stop');
  assert.equal(stop.judge.provider, 'pinned');
  assert.equal(stop.recoveryRoute, 'reconciliation_required');
});
