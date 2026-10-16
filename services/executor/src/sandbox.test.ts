import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { writeFile, unlink, mkdtemp, rm, readdir } from 'node:fs/promises';
import { readFileSync, readdirSync, chmodSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { createServer } from 'node:http';
import { ExecutionEvidenceStore } from './execution-evidence.js';
import { runExecutionWithEvidence } from './execution-boundary.js';
import {
  buildPreamble,
  buildSandboxEnvironment,
  executeCode,
  executorTempFile,
  resolveWorkspaceProfile,
  runSubprocess,
  validateSandboxUserCode,
} from './sandbox.js';

test('local sandbox attests cleanup after actual child closure and temporary removal', async () => {
  await withTemporaryExecutorRoot(async (root) => {
    const cleanup: string[] = [];
    const result = await executeCode(
      { executionId: 'exec-owned-cleanup', code: 'console.log("completed");', timeout: 2_000 },
      'http://127.0.0.1:9', 'cleanup-evidence-token', undefined, undefined,
      (status) => {
        assert.deepEqual(readdirSync(root), [], 'temporary files must be removed before attestation');
        cleanup.push(status);
      },
    );
    assert.equal(result.status, 'success', JSON.stringify(result));
    assert.deepEqual(cleanup, ['confirmed']);
  });
});

async function withTemporaryExecutorRoot(run: (root: string) => Promise<void>): Promise<void> {
  const root = await mkdtemp(join(tmpdir(), 'hsm-cleanup-proof-'));
  const previous = process.env['TMPDIR'];
  process.env['TMPDIR'] = root;
  try { await run(root); }
  finally {
    if (previous === undefined) delete process.env['TMPDIR'];
    else process.env['TMPDIR'] = previous;
    for (const child of await readdir(root)) chmodSync(join(root, child), 0o700);
    await rm(root, { recursive: true, force: true });
  }
}

test('temporary removal failure never attests confirmed cleanup', {
  skip: process.getuid?.() === 0,
}, async () => {
  await withTemporaryExecutorRoot(async (root) => {
    const cleanup: string[] = [];
    await assert.rejects(executeCode(
      { executionId: 'exec-cleanup-failed', code: 'console.log("effect completed");', timeout: 2_000 },
      'http://127.0.0.1:9', 'cleanup-evidence-token', undefined,
      () => {
        const temporary = readdirSync(root);
        assert.equal(temporary.length, 1);
        // A real host filesystem refusal at the owned resource boundary.
        chmodSync(join(root, temporary[0]!), 0o500);
      },
      (status) => cleanup.push(status),
    ), /EACCES|EPERM/);
    assert.deepEqual(cleanup, []);
  });
});

test('temporary cleanup failure preserves the original host observer error', {
  skip: process.getuid?.() === 0,
}, async () => {
  await withTemporaryExecutorRoot(async (root) => {
    const original = new Error('host sandbox receipt observer failed');
    const cleanup: string[] = [];
    await assert.rejects(executeCode(
      { executionId: 'exec-two-failures', code: 'console.log("effect completed");', timeout: 2_000 },
      'http://127.0.0.1:9', 'cleanup-evidence-token', undefined,
      () => {
        chmodSync(join(root, readdirSync(root)[0]!), 0o500);
        throw original;
      },
      (status) => cleanup.push(status),
    ), (error) => error === original);
    assert.deepEqual(cleanup, []);
  });
});

test('sandbox policy refusal attests that no resource cleanup was required', async () => {
  const cleanup: string[] = [];
  const result = await executeCode(
    { executionId: 'exec-policy-cleanup', code: 'await fetch("https://example.invalid");' },
    'http://127.0.0.1:9', 'cleanup-evidence-token', undefined, undefined,
    (status) => cleanup.push(status),
  );
  assert.equal(result.status, 'error');
  assert.match(result.error ?? '', /policy rejected/);
  assert.deepEqual(cleanup, ['not_required']);
});

test('disabled sandbox backend attests that no resource cleanup was required', async () => {
  const previous = process.env['HSM_EXECUTOR_SANDBOX_BACKEND'];
  process.env['HSM_EXECUTOR_SANDBOX_BACKEND'] = 'smolvm';
  try {
    const cleanup: string[] = [];
    const result = await executeCode(
      { executionId: 'exec-disabled-cleanup', code: 'console.log("not executed");' },
      'http://127.0.0.1:9', 'cleanup-evidence-token', undefined, undefined,
      (status) => cleanup.push(status),
    );
    assert.equal(result.status, 'error');
    assert.match(result.error ?? '', /disabled/);
    assert.deepEqual(cleanup, ['not_required']);
  } finally {
    if (previous === undefined) delete process.env['HSM_EXECUTOR_SANDBOX_BACKEND'];
    else process.env['HSM_EXECUTOR_SANDBOX_BACKEND'] = previous;
  }
});

test('sandbox spawn failure waits for closed pipes before attesting cleanup and unknown effects', {
  skip: process.getuid?.() === 0,
}, async () => {
  const cwd = await mkdtemp(join(tmpdir(), 'hsm-unsearchable-cwd-'));
  chmodSync(cwd, 0o000);
  try {
    const evidence = new ExecutionEvidenceStore();
    const result = await runExecutionWithEvidence(
      { executionId: 'exec-spawn-error-cleanup', cwd, code: 'console.log("unreachable");', timeout: 1_000 },
      (request, token, signal, sandbox, cleanup) => executeCode(request, 'http://127.0.0.1:9', token, signal, sandbox, cleanup),
      evidence,
    );
    assert.equal(result.status, 'error');
    assert.match(result.error ?? '', /EACCES/);
    assert.equal(result.executionEvidence?.outcome.status, 'unknown');
    assert.equal(result.executionEvidence?.cleanup, 'confirmed');
  } finally {
    chmodSync(cwd, 0o700);
    await rm(cwd, { recursive: true, force: true });
  }
});

test('governed local success retains trusted resource cleanup evidence', async () => {
  const result = await runExecutionWithEvidence(
    { executionId: 'exec-governed-cleanup', code: 'console.log("completed");', timeout: 2_000 },
    (request, token, signal, sandbox, cleanup) => executeCode(request, 'http://127.0.0.1:9', token, signal, sandbox, cleanup),
    new ExecutionEvidenceStore(),
  );
  assert.equal(result.status, 'success', JSON.stringify(result));
  assert.equal(result.executionEvidence?.outcome.status, 'succeeded');
  assert.equal(result.executionEvidence?.cleanup, 'confirmed');
});

test('sandbox timeout preserves unknown effects independently of confirmed cleanup', async () => {
  const result = await runExecutionWithEvidence(
    { executionId: 'exec-timeout-cleanup', code: 'console.log("started"); setInterval(() => {}, 1_000);', timeout: 2_000 },
    (request, token, signal, sandbox, cleanup) => executeCode(request, 'http://127.0.0.1:9', token, signal, sandbox, cleanup),
    new ExecutionEvidenceStore(),
  );
  assert.equal(result.status, 'error');
  assert.equal(result.exitCode, -1);
  assert.equal(result.executionEvidence?.outcome.status, 'unknown');
  assert.equal(result.executionEvidence?.cleanup, 'confirmed');
});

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

test('Linux sandboxed executeCode completes a real injected tools.call over loopback', { skip: process.platform !== 'linux' }, async () => {
  let received: unknown;
  const evidence = new ExecutionEvidenceStore();
  const server = createServer(async (req, res) => {
    if (req.method !== 'POST' || req.url !== '/tools/call') {
      res.writeHead(404).end();
      return;
    }
    const chunks: Buffer[] = [];
    for await (const chunk of req) chunks.push(Buffer.from(chunk));
    received = JSON.parse(Buffer.concat(chunks).toString('utf8'));
    const body = received as { executionId: string; evidenceToken: string; tool: string };
    evidence.recordToolResult(
      body.executionId,
      body.evidenceToken,
      body.tool,
      'linux-loopback-tool',
      { status: 'succeeded' },
      'not_required',
    );
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ ok: true, source: 'linux-sandbox-tool' }));
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  const port = typeof address === 'object' && address ? address.port : 0;
  const root = join(tmpdir(), `hsm-linux-e2e-${randomUUID()}`);
  await import('node:fs/promises').then(({ mkdir }) => mkdir(root));
  try {
    const result = await runExecutionWithEvidence(
      {
        executionId: 'exec-linux-real-tool-call',
        cwd: root,
        code: "console.log(JSON.stringify(await tools.call('linux_probe', { value: 7 })));",
        timeout: 5_000,
      },
      (scopedRequest, evidenceToken, terminalSignal, recordSandbox, recordCleanup) =>
        executeCode(
          scopedRequest,
          `http://127.0.0.1:${port}`,
          evidenceToken,
          terminalSignal,
          recordSandbox,
          recordCleanup,
        ),
      evidence,
    );
    assert.equal(result.status, 'success', JSON.stringify(result));
    assert.match(result.output ?? '', /linux-sandbox-tool/);
    assert.deepEqual(received, {
      tool: 'linux_probe',
      params: { value: 7 },
      executionId: 'exec-linux-real-tool-call',
      evidenceToken: (received as { evidenceToken: string }).evidenceToken,
    });
    assert.deepEqual(result.sandbox, {
      mechanism: 'landlock-seccomp',
      profile: 'read-only',
      enforced: true,
    });
    assert.deepEqual(result.toolResults, [
      { tool: 'linux_probe', source: 'linux-loopback-tool', outcome: { status: 'succeeded' }, cleanup: 'not_required', success: true },
    ]);
    assert.deepEqual(evidence.get('exec-linux-real-tool-call'), {
      schema: 'hsm.executor_execution_evidence.v2',
      outcome: { status: 'succeeded' }, cleanup: 'confirmed', phase: 'finished',
      toolResults: [{ tool: 'linux_probe', source: 'linux-loopback-tool', outcome: { status: 'succeeded' }, cleanup: 'not_required', success: true }],
      sandbox: { mechanism: 'landlock-seccomp', profile: 'read-only', enforced: true },
    });
  } finally {
    await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
    await import('node:fs/promises').then(({ rm }) => rm(root, { recursive: true, force: true }));
  }
});

test('Linux ordinary evidence retains confirmed sandbox state for failure, timeout, and resume', {
  skip: process.platform !== 'linux',
}, async () => {
  let answered = false;
  const server = createServer(async (req, res) => {
    if (req.method !== 'POST' || req.url !== '/elicit/check') {
      res.writeHead(404).end();
      return;
    }
    for await (const _chunk of req) { /* drain */ }
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify(answered
      ? { status: 'answered', response: { approved: true } }
      : { status: 'needs_response' }));
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  const port = typeof address === 'object' && address ? address.port : 0;
  const root = join(tmpdir(), `hsm-linux-evidence-lifecycle-${randomUUID()}`);
  await import('node:fs/promises').then(({ mkdir }) => mkdir(root));
  const evidence = new ExecutionEvidenceStore();
  const run = (code: string, timeout = 2_000, executionId = 'exec-linux-interaction-evidence') => runExecutionWithEvidence(
    { executionId, cwd: root, code, timeout },
    (scopedRequest, evidenceToken, terminalSignal, recordSandbox, recordCleanup) =>
      executeCode(
        scopedRequest,
        `http://127.0.0.1:${port}`,
        evidenceToken,
        terminalSignal,
        recordSandbox,
        recordCleanup,
      ),
    evidence,
  );
  const expected = { mechanism: 'landlock-seccomp', profile: 'read-only', enforced: true } as const;
  try {
    const failure = await run('throw new Error("expected failure")', 2_000, 'exec-linux-failure-evidence');
    assert.equal(failure.status, 'error');
    assert.deepEqual(failure.sandbox, expected);
    assert.deepEqual(evidence.get(failure.executionId)?.sandbox, expected);

    // Allow the kernel launcher to finish its attested startup even under an
    // emulated architecture; the timeout contract concerns the confined
    // worker, not a host-speed race before Landlock/seccomp installation.
    const timeout = await run('setInterval(() => {}, 1_000); await new Promise(() => {});', 2_000, 'exec-linux-timeout-evidence');
    assert.equal(timeout.status, 'error');
    assert.equal(timeout.exitCode, -1);
    assert.deepEqual(timeout.sandbox, expected);
    assert.deepEqual(evidence.get(timeout.executionId)?.sandbox, expected);
    await assert.rejects(run('console.log("must not execute");', 2_000, timeout.executionId), /reconciliation required/);

    const waiting = await run('console.log(JSON.stringify(await tools.elicit({message: "approve"})));');
    assert.equal(waiting.status, 'waiting_for_interaction');
    assert.deepEqual(waiting.sandbox, expected);
    assert.deepEqual(evidence.get(waiting.executionId)?.sandbox, expected);

    answered = true;
    const resumed = await run('console.log(JSON.stringify(await tools.elicit({message: "approve"})));');
    assert.equal(resumed.status, 'success', JSON.stringify(resumed));
    assert.deepEqual(resumed.sandbox, expected);
    assert.deepEqual(evidence.get(resumed.executionId)?.sandbox, expected);
  } finally {
    await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
    await import('node:fs/promises').then(({ rm }) => rm(root, { recursive: true, force: true }));
  }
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
    5_000,
    controller.signal,
  );
  setTimeout(() => controller.abort(), 25);

  try {
    const result = await pending;
    assert.equal(result.exitCode, 0, JSON.stringify(result));
    assert(Date.now() - started < 2_000, 'host abort must beat the sandbox timeout');
  } finally {
    await unlink(script).catch(() => {});
  }
});

test('late terminal acknowledgement cannot overwrite an already-fired sandbox timeout', async (t) => {
  const script = join(tmpdir(), `hsm-stop-race-${randomUUID()}.mjs`);
  await writeFile(script, 'setInterval(() => {}, 1000);', 'utf8');
  const controller = new AbortController();
  // Virtualize only the external clock. Spawn, SIGKILL, pipe closure, and
  // child reaping remain real; synchronous tick/abort precede any close event.
  t.mock.timers.enable({ apis: ['setTimeout'] });
  try {
    const pending = runSubprocess(process.execPath, script, process.cwd(), buildSandboxEnvironment(process.env), 100, controller.signal);
    t.mock.timers.tick(100);
    controller.abort();
    const result = await pending;
    assert.equal(result.closed, true);
    assert.equal(result.exitCode, -1, 'a late terminal signal must not convert timeout into success');
  } finally {
    t.mock.timers.reset();
    await unlink(script);
  }
});

test('sandbox timeout is uncatchable by guest SIGTERM handlers', async () => {
  const script = join(tmpdir(), `hsm-timeout-handler-${randomUUID()}.mjs`);
  await writeFile(script, 'process.on("SIGTERM", () => console.log("caught termination")); console.log("started"); setInterval(() => {}, 1000);');
  try {
    const result = await runSubprocess(process.execPath, script, process.cwd(), buildSandboxEnvironment(process.env), 2_000);
    assert.equal(result.exitCode, -1);
    assert.equal(result.closed, true);
    assert.match(result.stdout, /started/);
    assert.doesNotMatch(result.stdout, /caught termination/);
  } finally { await unlink(script); }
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
      PATH: '/tmp/request-controlled-bin',
      EXPLICIT_SANDBOX_VALUE: 'allowed',
      NODE_OPTIONS: '--allow-fs-read=* --allow-child-process',
      NODE_PATH: '/tmp/attacker-modules',
      LD_AUDIT: '/tmp/attacker-audit.so',
      GLIBC_TUNABLES: 'glibc.malloc.check=3',
      DYLD_INSERT_LIBRARIES: '/tmp/attacker.dylib',
    },
  );

  assert.equal(env.PATH, '/usr/bin');
  assert.equal(env.HOME, undefined);
  assert.equal(env.LANG, 'en_US.UTF-8');
  assert.equal(env.EXPLICIT_SANDBOX_VALUE, 'allowed');
  assert.equal(env.NODE_OPTIONS, undefined);
  assert.equal(env.NODE_PATH, undefined);
  assert.equal(env.LD_AUDIT, undefined);
  assert.equal(env.GLIBC_TUNABLES, undefined);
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
      5_000,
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
      5_000,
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

test('terminal cancellation before Linux confirmation retains closure without inventing enforcement', {
  skip: process.platform !== 'linux',
}, async () => {
  const root = await mkdtemp(join(tmpdir(), 'hsm-early-linux-abort-'));
  const script = join(root, 'worker.mjs');
  const launcher = join(root, 'quiet-launcher');
  const previousLauncher = process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER;
  await writeFile(script, 'setInterval(() => {}, 1000);');
  // Trusted launcher double deliberately never confirms policy installation.
  await writeFile(launcher, '#!/bin/sh\nexec /bin/sleep 30\n', { mode: 0o700 });
  process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER = launcher;
  const controller = new AbortController();
  controller.abort();
  try {
    const result = await runSubprocess(process.execPath, script, root, process.env, 5_000, controller.signal);
    assert.equal(result.closed, true, 'the direct child and pipes must close');
    assert.equal(result.exitCode, 0, JSON.stringify(result));
    assert.equal(result.failure, undefined, 'intentional early cancellation is not a launch failure');
    assert.equal(result.sandbox, undefined, 'cancellation must never invent enforcement evidence');
  } finally {
    if (previousLauncher === undefined) delete process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER;
    else process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER = previousLauncher;
    await rm(root, { recursive: true, force: true });
  }
});

test('terminal cancellation does not hide a Linux launcher spawn failure', {
  skip: process.platform !== 'linux',
}, async () => {
  const root = await mkdtemp(join(tmpdir(), 'hsm-linux-spawn-failure-'));
  const script = join(root, 'worker.mjs');
  const launcher = join(root, 'broken-launcher');
  const previousLauncher = process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER;
  await writeFile(script, 'console.log("must not execute");');
  await writeFile(launcher, '#!/nonexistent-hsm-test-interpreter\n', { mode: 0o700 });
  process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER = launcher;
  const controller = new AbortController();
  controller.abort();
  try {
    const result = await runSubprocess(process.execPath, script, root, process.env, 5_000, controller.signal);
    assert.equal(result.closed, true);
    assert.equal(result.exitCode, 1);
    assert.match(result.failure?.message ?? '', /ENOENT|spawn failed/);
    assert.equal(result.sandbox, undefined);
  } finally {
    if (previousLauncher === undefined) delete process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER;
    else process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER = previousLauncher;
    await rm(root, { recursive: true, force: true });
  }
});
