import assert from 'node:assert/strict';
import { mkdtemp, readdir, rm, utimes, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { OPERATOR_ALLOWLIST_ENV, claudeChildEnv } from './child_env.js';
import { buildClaudeCliEnv, sweepOrphanedMcpConfigs } from './runner.js';

const HOST: NodeJS.ProcessEnv = {
  PATH: '/usr/bin',
  HOME: '/home/agent',
  LC_ALL: 'C',
  ANTHROPIC_API_KEY: 'provider-key',
  GITHUB_TOKEN: 'ghp_host',
  OPENAI_API_KEY: 'sk-other-provider',
  AWS_SECRET_ACCESS_KEY: 'aws-secret',
  DATABASE_URL: 'postgres://owner@db/company',
  HSM_COMPANY_API_BEARER_TOKEN: 'company-bearer',
  HSM_EXECUTOR_CONTROL_TOKEN: 'executor-control',
  HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN: 'platform-principal',
};

test('the claude child gets only allowlisted host variables', () => {
  const env = buildClaudeCliEnv({ task_id: 't1', prompt: 'p' }, HOST);

  for (const leaked of [
    'GITHUB_TOKEN',
    'OPENAI_API_KEY',
    'AWS_SECRET_ACCESS_KEY',
    'DATABASE_URL',
    'HSM_COMPANY_API_BEARER_TOKEN',
    'HSM_EXECUTOR_CONTROL_TOKEN',
    'HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN',
  ]) {
    assert.equal(env[leaked], undefined, `${leaked} must not reach the claude child`);
  }
  assert.equal(env['PATH'], '/usr/bin');
  assert.equal(env['HOME'], '/home/agent');
  assert.equal(env['LC_ALL'], 'C');
  assert.equal(env['ANTHROPIC_API_KEY'], 'provider-key', 'the CLI still needs its provider');
  assert.equal(env['CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC'], '1');
});

test('request and operator choices are the only ways to widen the child env', () => {
  const env = buildClaudeCliEnv(
    { task_id: 't1', prompt: 'p', env: { HSM_COMPANY_ID: 'c1' }, resume_token: 'r1' },
    { ...HOST, [OPERATOR_ALLOWLIST_ENV]: 'AWS_PROFILE, not a name, GITHUB_TOKEN', AWS_PROFILE: 'bedrock' },
  );

  assert.equal(env['HSM_COMPANY_ID'], 'c1', 'explicit request values pass');
  assert.equal(env['HSM_RESUME_TOKEN'], 'r1');
  assert.equal(env['AWS_PROFILE'], 'bedrock', 'operator-named variables pass');
  assert.equal(env['GITHUB_TOKEN'], 'ghp_host', 'the operator may knowingly allow a credential');
  assert.equal(env['AWS_SECRET_ACCESS_KEY'], undefined);
});

test('explicit values override host values', () => {
  const env = claudeChildEnv({ HOME: '/home/agent' }, { HOME: '/run/scratch' });
  assert.equal(env['HOME'], '/run/scratch');
});

test('the sweep removes MCP configs whose owner process is gone', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'hsm-mcp-sweep-'));
  try {
    const uuid = '0f8fad5b-d9cb-469f-a165-70867728950e';
    const dead = `hsm-mcp-111-${uuid}.json`;
    const live = `hsm-mcp-222-${uuid}.json`;
    const own = `hsm-mcp-${process.pid}-${uuid}.json`;
    const oldLegacy = `hsm-mcp-${uuid}.json`;
    const freshLegacy = 'hsm-mcp-6fa459ea-ee8a-3ca4-894e-db77e160355e.json';
    const unrelated = 'hsm-mcp-notes.json';
    for (const name of [dead, live, own, oldLegacy, freshLegacy, unrelated]) {
      await writeFile(join(dir, name), '{}');
    }
    const now = Date.now();
    const twoDaysAgo = new Date(now - 2 * 24 * 60 * 60 * 1000);
    await utimes(join(dir, oldLegacy), twoDaysAgo, twoDaysAgo);

    const removed = await sweepOrphanedMcpConfigs(dir, (pid) => pid === 222, now);

    assert.deepEqual(removed.sort(), [dead, oldLegacy].sort());
    assert.deepEqual((await readdir(dir)).sort(), [freshLegacy, live, own, unrelated].sort());
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
