import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';

const adapter = resolve('scripts/agent-research-openjev-judge.mjs');

test('Open JEV adapter groups candidates within Choice limits and maps probabilities', () => {
  const root = mkdtempSync(join(tmpdir(), 'openjev-judge-test-'));
  try {
    const mock = join(root, 'mock-fetch.mjs');
    writeFileSync(mock, `globalThis.fetch = async (url, options) => {
  if (new URL(url).pathname !== '/decide') throw new Error('wrong endpoint');
  const request = JSON.parse(options.body);
  if (request.questions.some(question => question.options.length > 8)) {
    throw new Error('too many options');
  }
  const results = request.questions.map(question => {
    const count = question.options.length - 1;
    const probabilities = { none: 0.2 };
    for (let index = 0; index < count; index++) probabilities['c' + index] = 0.8 / count;
    return { id: question.id, probabilities };
  });
  return Response.json({ results });
};
`);
    const candidates = Array.from({ length: 8 }, (_, index) => ({
      id: `candidate-${index}`, path: `src/file-${index}.ts`, kind: 'file', preview: 'source',
    }));
    const result = spawnSync(adapter, [], { encoding: 'utf8', timeout: 10_000,
      input: JSON.stringify({ schema: 'hsm.agent_research_judge.v1',
        question: 'Where is the pool closed?', stage: 'file-preview', candidates }),
      env: { ...process.env, OPENJEV_URL: 'http://127.0.0.1:8766',
        NODE_OPTIONS: `--import=${mock}` } });
    assert.equal(result.status, 0, result.stderr);
    const scores = JSON.parse(result.stdout).scores;
    assert.deepEqual(scores.map((row) => row.id), candidates.map((row) => row.id));
    assert.ok(scores[0].score > 0.36 && scores[0].score < 0.37);
    assert.equal(scores[7].score, 0.8);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
