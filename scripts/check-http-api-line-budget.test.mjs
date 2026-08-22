import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import test from 'node:test';

const root = new URL('../', import.meta.url);

test('http_api is a <=500-line orchestrator with company and ops seams', () => {
  const source = readFileSync(new URL('../src/company_os/http_api.rs', import.meta.url), 'utf8');
  assert.ok(source.split('\n').length <= 500, 'http_api.rs must stay at or below 500 lines');
  assert.ok(existsSync(new URL('../src/company_os/http_companies.rs', import.meta.url)));
  assert.ok(existsSync(new URL('../src/company_os/http_ops.rs', import.meta.url)));
});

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
