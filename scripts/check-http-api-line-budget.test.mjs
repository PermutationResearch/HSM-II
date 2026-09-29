import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import test from 'node:test';

const root = new URL('../', import.meta.url);

test('line-budget command fails by default when the configured cap is exceeded', () => {
  const result = spawnSync('bash', ['scripts/check-http-api-line-budget.sh'], {
    cwd: root,
    encoding: 'utf8',
    env: { ...process.env, HSM_HTTP_API_LINE_BUDGET: '1' },
  });
  assert.notEqual(result.status, 0, `${result.stdout}\n${result.stderr}`);
});

test('line-budget command passes at the checked-in 500-line ratchet', () => {
  execFileSync('bash', ['scripts/check-http-api-line-budget.sh'], {
    cwd: root,
    stdio: 'pipe',
  });
});
