import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  ExecutionSourceRegistry,
  executionSourceMutationAuthorized,
} from './source-registry.js';
import type { ToolSource } from './types.js';

function source(endpoint: string, token: string): ToolSource {
  return {
    name: 'company_os',
    type: 'mcp',
    endpoint,
    description: 'Company OS tools',
    headers: { Authorization: `Bearer ${token}` },
    enabled: true,
  };
}

test('same-named task sources stay isolated by execution id', () => {
  const registry = new ExecutionSourceRegistry();
  registry.register('exec-a', source('http://company/a/task/1', 'secret-a'));
  registry.register('exec-b', source('http://company/b/task/2', 'secret-b'));

  assert.equal(
    registry.resolve('exec-a', [], 'company_os')?.endpoint,
    'http://company/a/task/1',
  );
  assert.equal(
    registry.resolve('exec-b', [], 'company_os')?.endpoint,
    'http://company/b/task/2',
  );
});

test('sandbox-visible source listings never expose endpoints or headers', () => {
  const registry = new ExecutionSourceRegistry();
  registry.register('exec-public', source('http://private/task/1', 'company-bearer'));

  assert.deepEqual(registry.listPublic('exec-public', []), [
    {
      name: 'company_os',
      type: 'mcp',
      description: 'Company OS tools',
      enabled: true,
    },
  ]);
});

test('cleanup and expiry remove only the matching execution overlay', () => {
  let now = 1_000;
  const registry = new ExecutionSourceRegistry({ ttlMs: 100, now: () => now });
  registry.register('exec-a', source('http://company/a', 'a'));
  registry.register('exec-b', source('http://company/b', 'b'));
  registry.remove('exec-a');
  assert.equal(registry.resolve('exec-a', [], 'company_os'), undefined);
  assert.equal(registry.resolve('exec-b', [], 'company_os')?.endpoint, 'http://company/b');

  now = 1_101;
  assert.equal(registry.resolve('exec-b', [], 'company_os'), undefined);
});

test('active execution source access refreshes the inactivity expiry', () => {
  let now = 1_000;
  const registry = new ExecutionSourceRegistry({ ttlMs: 100, now: () => now });
  registry.register('exec-live', source('http://company/live', 'live'));

  now = 1_090;
  registry.touch('exec-live');
  assert.equal(
    registry.resolve('exec-live', [], 'company_os')?.endpoint,
    'http://company/live',
  );

  now = 1_101;
  assert.equal(
    registry.resolve('exec-live', [], 'company_os')?.endpoint,
    'http://company/live',
  );
});

test('execution source mutation requires a matching host-only bearer', () => {
  const env = { HSM_EXECUTOR_SOURCE_ADMIN_TOKEN: 'source-admin-secret' };
  assert.equal(
    executionSourceMutationAuthorized('Bearer source-admin-secret', env),
    true,
  );
  assert.equal(executionSourceMutationAuthorized('Bearer wrong', env), false);
  assert.equal(executionSourceMutationAuthorized(undefined, env), false);
  assert.equal(executionSourceMutationAuthorized('Bearer source-admin-secret', {}), false);
  assert.equal(
    executionSourceMutationAuthorized('Bearer company-api-secret', {
      HSM_COMPANY_API_BEARER_TOKEN: 'company-api-secret',
    }),
    false,
  );
});

test('execution overlays reject non-reserved source names', () => {
  const registry = new ExecutionSourceRegistry();
  assert.throws(
    () =>
      registry.register('exec-a', {
        ...source('http://company/a', 'secret-a'),
        name: 'attacker_source',
      }),
    /source is not execution-scoped/,
  );
});

test('execution overlay registration is idempotent but cannot replace a live route', () => {
  const registry = new ExecutionSourceRegistry();
  registry.register('exec-a', source('http://company/a', 'secret-a'));
  assert.doesNotThrow(() =>
    registry.register('exec-a', source('http://company/a', 'secret-a')),
  );
  assert.throws(
    () => registry.register('exec-a', source('http://company/other', 'secret-b')),
    /already registered with different configuration/,
  );
});

test('metadata listing alone cannot refresh an execution overlay', () => {
  let now = 1_000;
  const registry = new ExecutionSourceRegistry({ ttlMs: 100, now: () => now });
  registry.register('exec-a', source('http://company/a', 'secret-a'));
  now = 1_090;
  assert.equal(registry.listPublic('exec-a', []).length, 1);
  now = 1_101;
  assert.equal(registry.listPublic('exec-a', []).length, 0);
});

test('global source mutation is protected by the same host-only bearer', () => {
  const server = readFileSync(new URL('./server.ts', import.meta.url), 'utf8');
  const branchStart = server.indexOf("} else if (method === 'POST' && url === '/sources')");
  const branchEnd = server.indexOf("// GET /health", branchStart);
  assert(branchStart >= 0 && branchEnd > branchStart, 'missing global source mutation route');
  const branch = server.slice(branchStart, branchEnd);
  assert.match(branch, /executionSourceMutationAuthorized\(req\.headers\.authorization\)/);
  assert(
    branch.indexOf('executionSourceMutationAuthorized') < branch.indexOf('readBody(req)'),
    'authorization must be checked before reading or applying the source payload',
  );
});

test('server schedules expiry sweeping and capability-checks scoped metadata', () => {
  const server = readFileSync(new URL('./server.ts', import.meta.url), 'utf8');
  assert.match(server, /setInterval\([^]*executionSourceRegistry\.sweepExpired/);
  for (const routeMarker of [
    "// GET /tools/search?q=...",
    "// GET /tools/describe/:name",
    "// GET /sources",
  ]) {
    const start = server.indexOf(routeMarker);
    const end = server.indexOf('\n      //', start + routeMarker.length);
    const branch = server.slice(start, end < 0 ? undefined : end);
    assert.match(branch, /authorizeExecutionMetadata/);
  }
  const authorizeStart = server.indexOf('function authorizeExecutionMetadata');
  const authorizeEnd = server.indexOf('\n}\n', authorizeStart);
  const authorize = server.slice(authorizeStart, authorizeEnd);
  assert.doesNotMatch(
    authorize,
    /executionSourceRegistry\.touch/,
    'metadata-only access must not extend credential retention',
  );
});

test('Company OS launcher provisions a shared source-admin bearer before child startup', () => {
  const launcher = readFileSync(
    new URL('../../../scripts/company-os-up.sh', import.meta.url),
    'utf8',
  );
  const envExample = readFileSync(
    new URL('../../../.env.example', import.meta.url),
    'utf8',
  );
  assert.match(envExample, /HSM_EXECUTOR_SOURCE_ADMIN_TOKEN/);
  assert.match(launcher, /ensure_executor_source_admin_token/);
  assert.match(launcher, /export HSM_EXECUTOR_SOURCE_ADMIN_TOKEN/);
  const functionStart = launcher.indexOf('ensure_executor_source_admin_token()');
  const functionEnd = launcher.indexOf('\n}\n', functionStart);
  const tokenFunction = launcher.slice(functionStart, functionEnd);
  assert.doesNotMatch(tokenFunction, /HSM_COMPANY_API_BEARER|HSM_COMPANY_API_TOKEN/);
  assert(
    launcher.indexOf('ensure_executor_source_admin_token') <
      launcher.lastIndexOf('start_executor'),
    'source-admin bearer must be prepared before executor and Console child startup',
  );
});
