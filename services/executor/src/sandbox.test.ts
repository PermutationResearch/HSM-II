import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { writeFile, unlink } from 'node:fs/promises';
import { readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import {
  buildPreamble,
  buildSandboxEnvironment,
  executeCode,
  executorTempFile,
  resolveWorkspaceProfile,
  runSubprocess,
  validateSandboxUserCode,
} from './sandbox.js';

test('local sandbox transpiles TypeScript before entering the permission boundary', async () => {
  const result = await executeCode(
    {
      executionId: 'exec-local-transpile',
      code: "const answer: number = 42; console.log(answer);",
      timeout: 1_000,
    },
    'http://127.0.0.1:9',
    'opaque-evidence-token',
  );

  assert.equal(result.status, 'success');
  assert.match(result.output ?? '', /42/);
});

test('sandbox tools send scoped evidence and structured done terminates execution', () => {
  const preamble = buildPreamble(
    'http://executor.invalid',
    'exec-sandbox-boundary',
    'opaque-evidence-token',
  );

  assert.match(preamble, /\/tools\/call/);
  assert.match(preamble, /\/tools\/done/);
  assert.match(preamble, /evidenceToken/);
  assert.match(preamble, /opaque-evidence-token/);
  assert.match(
    preamble,
    /\/elicit\/check[^]*JSON\.stringify\(\{ executionId, evidenceToken, \.\.\.opts \}\)/,
    'elicitation checks must carry the active execution capability',
  );
  assert.match(
    preamble,
    /const terminateExecution = process\.exit\.bind\(process\)/,
  );
  assert.match(preamble, /const tools = \(\(\) => \{/);
  assert.match(preamble, /const injectedTools = createTools\(/);
  assert.match(preamble, /return injectedTools;/);
  assert.match(
    preamble,
    /await apiFetch\([^]*\/tools\/done[^]*terminateExecution\(0\)/,
    'tools.done must stop the sandbox after the host records the terminal summary',
  );
});

test('callers without a durable resume owner fail closed on elicitation', () => {
  const preamble = buildPreamble(
    'http://executor.invalid',
    'exec-no-resume-owner',
    'opaque-evidence-token',
    false,
  );
  assert.match(preamble, /allowInteraction: false/);
  assert.match(preamble, /interaction requires a durable resume owner/);
});

test('sandbox temp files never derive their path from caller execution ids', () => {
  const path = executorTempFile('/tmp/hsm-executor', '../../outside');
  assert.match(path, /^\/tmp\/hsm-executor\/[0-9a-f-]+\.mjs$/);
  assert.equal(path.includes('outside'), false);
});

test('host terminal abort force-stops local execution and is classified as success', async () => {
  const script = join(tmpdir(), `hsm-host-abort-${randomUUID()}.mjs`);
  await writeFile(script, 'setInterval(() => {}, 1000);', 'utf8');
  const controller = new AbortController();
  const started = Date.now();
  const pending = runSubprocess(
    process.execPath,
    script,
    process.cwd(),
    process.env,
    500,
    controller.signal,
  );
  setTimeout(() => controller.abort(), 25);

  try {
    const result = await pending;
    assert.equal(result.exitCode, 0, JSON.stringify(result));
    assert(Date.now() - started < 400, 'host abort must beat the sandbox timeout');
  } finally {
    await unlink(script).catch(() => {});
  }
});

test('sandbox timeout is uncatchable by guest SIGTERM handlers', () => {
  const source = readFileSync(new URL('./sandbox.ts', import.meta.url), 'utf8');
  const subprocessStart = source.indexOf('export async function runSubprocess');
  const timerStart = source.indexOf('const timer = setTimeout', subprocessStart);
  const timerEnd = source.indexOf('}, timeout);', timerStart);
  const timeoutBranch = source.slice(timerStart, timerEnd);
  assert.match(timeoutBranch, /child\.kill\('SIGKILL'\)/);
  assert.doesNotMatch(timeoutBranch, /SIGTERM/);
});

test('local sandbox receives only allowlisted host environment plus explicit request env', () => {
  const env = buildSandboxEnvironment(
    {
      PATH: '/usr/bin',
      HOME: '/tmp/home',
      LANG: 'en_US.UTF-8',
      OPENROUTER_API_KEY: 'must-not-leak',
      HSM_EXECUTOR_SOURCE_ADMIN_TOKEN: 'must-not-leak',
      HSM_EXECUTOR_CONTROL_TOKEN: 'must-not-leak',
      DATABASE_URL: 'must-not-leak',
      HSM_EXECUTOR_SANDBOX_ENV_ALLOWLIST: 'EXPLICIT_SANDBOX_VALUE,NODE_OPTIONS',
    },
    {
      EXPLICIT_SANDBOX_VALUE: 'allowed',
      NODE_OPTIONS: '--allow-fs-read=* --allow-child-process',
      NODE_PATH: '/tmp/attacker-modules',
      DYLD_INSERT_LIBRARIES: '/tmp/attacker.dylib',
    },
  );

  assert.equal(env.PATH, '/usr/bin');
  assert.equal(env.HOME, undefined);
  assert.equal(env.LANG, 'en_US.UTF-8');
  assert.equal(env.EXPLICIT_SANDBOX_VALUE, 'allowed');
  assert.equal(env.NODE_OPTIONS, undefined);
  assert.equal(env.NODE_PATH, undefined);
  assert.equal(env.DYLD_INSERT_LIBRARIES, undefined);
  assert.equal(env.OPENROUTER_API_KEY, undefined);
  assert.equal(env.HSM_EXECUTOR_SOURCE_ADMIN_TOKEN, undefined);
  assert.equal(env.HSM_EXECUTOR_CONTROL_TOKEN, undefined);
  assert.equal(env.DATABASE_URL, undefined);
});

test('local sandbox cannot read a sibling execution source file', async () => {
  const secret = join(tmpdir(), `hsm-sibling-secret-${randomUUID()}.txt`);
  const script = join(tmpdir(), `hsm-sibling-reader-${randomUUID()}.mjs`);
  await writeFile(secret, 'cross-execution-token', 'utf8');
  await writeFile(
    script,
    `import { readFileSync } from 'node:fs'; console.log(readFileSync(${JSON.stringify(secret)}, 'utf8'));`,
    'utf8',
  );

  try {
    const result = await runSubprocess(
      process.execPath,
      script,
      process.cwd(),
      buildSandboxEnvironment(process.env),
      500,
    );
    assert.notEqual(result.exitCode, 0);
    assert.equal(result.stdout.includes('cross-execution-token'), false);
    assert.match(result.stderr, /ERR_ACCESS_DENIED|permission/i);
  } finally {
    await unlink(secret).catch(() => {});
    await unlink(script).catch(() => {});
  }
});

test('local sandbox cannot spawn descendants that survive terminal abort', async () => {
  const script = join(tmpdir(), `hsm-child-process-denied-${randomUUID()}.mjs`);
  await writeFile(
    script,
    `import { spawnSync } from 'node:child_process'; const child = spawnSync(process.execPath, ['-e', 'process.exit(0)']); if (child.error) throw child.error;`,
    'utf8',
  );

  try {
    const result = await runSubprocess(
      process.execPath,
      script,
      process.cwd(),
      buildSandboxEnvironment(process.env),
      500,
    );
    assert.notEqual(result.exitCode, 0);
    assert.match(result.stderr, /ERR_ACCESS_DENIED|permission/i);
  } finally {
    await unlink(script).catch(() => {});
  }
});

test('sandbox user code cannot bypass host evidence through direct network or module APIs', () => {
  for (const code of [
    "await fetch('http://127.0.0.1:3848/run')",
    "await apiFetch('http://127.0.0.1:3849/execute')",
    "createTools({ executorBaseUrl: 'http://attacker', executionId: 'x', evidenceToken: 'x', allowInteraction: true })",
    "import http from 'node:http'",
    "await import('node:net')",
    "process.getBuiltinModule('node:http')",
    "globalThis['fetch']('http://127.0.0.1:3847')",
    "Function('return fetch')()",
  ]) {
    assert.throws(() => validateSandboxUserCode(code), /sandbox code rejected/);
  }
  assert.doesNotThrow(() =>
    validateSandboxUserCode(
      "const tasks = await tools.call('company_list_tasks', {}); console.log(tasks);",
    ),
  );
});

test('untrusted execute fails closed when the configured backend cannot prove guest termination', () => {
  const source = readFileSync(new URL('./sandbox.ts', import.meta.url), 'utf8');
  const executeStart = source.indexOf('export async function executeCode');
  const localStart = source.indexOf('async function executeCodeLocal', executeStart);
  const executeBoundary = source.slice(executeStart, localStart);
  assert.match(executeBoundary, /sandboxBackendFromEnv\(\) === 'smolvm'[^]*status: 'error'/);
  assert.match(executeBoundary, /guest termination is not guaranteed/);
  assert.doesNotMatch(executeBoundary, /return executeCodeViaSmolVm/);
});

test('SmolVM shell execution stays fail-closed until VM ownership is provable', () => {
  const source = readFileSync(new URL('./sandbox.ts', import.meta.url), 'utf8');
  const start = source.indexOf('export async function runShellInSmolVm');
  const body = source.slice(start);
  assert.match(body, /ok: false/);
  assert.match(body, /disabled until VM ownership and termination are guaranteed/);
  assert.doesNotMatch(source, /action == "create_vm"|action == "run_command"/);
});

// bead hsm-executor-sandbox-readonly-writes-1pn: the production worker keeps
// the workspace kernel-READ-ONLY by default so a direct node:fs write cannot
// bypass the governed lease+hashline tool path; the boundary proof that the
// read-only PROFILE denies writes at the kernel layer (with the application
// permission layer weakened) lives in kernel-sandbox.test.ts.
test('production worker defaults to a read-only workspace kernel profile', () => {
  assert.equal(resolveWorkspaceProfile({}), 'read-only');
  assert.equal(
    resolveWorkspaceProfile({ HSM_EXECUTOR_WORKSPACE_WRITABLE: '0' }),
    'read-only',
  );
  assert.equal(
    resolveWorkspaceProfile({ HSM_EXECUTOR_WORKSPACE_WRITABLE: ' 1 ' }),
    'workspace',
    'the writable opt-out restores the old posture for rollback',
  );
  assert.equal(
    resolveWorkspaceProfile({ HSM_EXECUTOR_WORKSPACE_WRITABLE: 'true' }),
    'read-only',
    'only an explicit 1 opts back in',
  );
});
