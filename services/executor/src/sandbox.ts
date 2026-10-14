/**
 * TypeScript sandbox runner.
 *
 * Prepends a preamble that injects `tools` as a global, writes the combined
 * source to a temp file, and runs it with tsx.  If the code calls
 * tools.elicit() for the first time the subprocess exits non-zero with a
 * special marker line on stderr — the runner detects this and returns
 * `waiting_for_interaction` instead of an error.
 */

import { prepareSandboxLaunch, SandboxProcess, SandboxStartupError } from './sandbox-process.js';
import { realpathSync } from 'node:fs';
import {
  type SandboxAttestation,
} from './kernel-sandbox.js';
import { writeFile, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import ts from 'typescript';
import type {
  ExecuteRequest,
  ExecuteResult,
  ElicitationRequest,
  ShellRunRequest,
  ShellSessionCloseResult,
  ShellRunResult,
} from './types.js';

/** Marker printed to stderr when ElicitationNeeded is thrown. */
const ELICIT_MARKER = '__HSM_ELICITATION_NEEDED__:';
const MAX_SUBPROCESS_OUTPUT_BYTES = Math.max(
  1024,
  Number.parseInt(process.env['HSM_EXECUTOR_MAX_OUTPUT_BYTES'] ?? '1048576', 10) || 1_048_576,
);

const SANDBOX_HOST_ENV_ALLOWLIST = [
  'PATH',
  'TMPDIR',
  'TMP',
  'TEMP',
  'SHELL',
  'USER',
  'LOGNAME',
  'LANG',
  'LC_ALL',
  'LC_CTYPE',
  'TERM',
  'COLORTERM',
  'NO_COLOR',
  'FORCE_COLOR',
] as const;

const SANDBOX_RESERVED_ENV_KEYS = new Set([
  'NODE_OPTIONS',
  'NODE_PATH',
  'GLIBC_TUNABLES',
  'GCONV_PATH',
  'LOCPATH',
  'HOSTALIASES',
  'OPENSSL_CONF',
  'OPENSSL_MODULES',
  'RES_OPTIONS',
]);

function sandboxEnvironmentKeyAllowed(key: string, requested: ReadonlySet<string>): boolean {
  if (
    SANDBOX_RESERVED_ENV_KEYS.has(key) ||
    key.startsWith('DYLD_') ||
    key.startsWith('LD_') ||
    key.startsWith('MALLOC_')
  ) return false;
  // Host launcher inputs remain host-owned. Request values may populate only
  // separately allowlisted guest keys, never replace PATH/TMPDIR/locale/etc.
  if ((SANDBOX_HOST_ENV_ALLOWLIST as readonly string[]).includes(key)) return false;
  return requested.has(key);
}

export function buildSandboxEnvironment(
  hostEnv: NodeJS.ProcessEnv,
  requestEnv: Record<string, string> = {},
): NodeJS.ProcessEnv {
  const sanitized: NodeJS.ProcessEnv = {};
  for (const key of SANDBOX_HOST_ENV_ALLOWLIST) {
    const value = hostEnv[key];
    if (value !== undefined) sanitized[key] = value;
  }
  const requested = new Set(
    (hostEnv['HSM_EXECUTOR_SANDBOX_ENV_ALLOWLIST'] ?? '')
      .split(',')
      .map((key) => key.trim())
      .filter(Boolean),
  );
  for (const [key, value] of Object.entries(requestEnv)) {
    if (sandboxEnvironmentKeyAllowed(key, requested)) sanitized[key] = value;
  }
  return sanitized;
}

export function buildPreamble(
  executorBaseUrl: string,
  executionId: string,
  evidenceToken: string,
  allowInteraction = true,
): string {
  return `
const tools = (() => {
const terminateExecution = process.exit.bind(process);

class ElicitationNeeded extends Error {
  executionId: string;
  request: unknown;

  constructor(executionId: string, request: unknown) {
    super(\`elicitation_needed:\${executionId}\`);
    this.name = 'ElicitationNeeded';
    this.executionId = executionId;
    this.request = request;
  }
}

async function apiFetch(url: string, init?: RequestInit): Promise<unknown> {
  const res = await fetch(url, init);
  if (!res.ok) {
    const text = await responseTextLimited(res).catch(() => '');
    throw new Error(\`executor API \${url} → \${res.status}: \${text}\`);
  }
  return res.json();
}

async function responseTextLimited(res: Response, maxBytes = 65536): Promise<string> {
  if (!res.body) return '';
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let text = '';
  let bytes = 0;
  while (bytes < maxBytes) {
    const { done, value } = await reader.read();
    if (done) break;
    const take = value.subarray(0, Math.max(0, maxBytes - bytes));
    bytes += take.byteLength;
    text += decoder.decode(take, { stream: bytes < maxBytes });
    if (take.byteLength < value.byteLength) {
      text += '\\n[truncated]';
      await reader.cancel().catch(() => {});
      break;
    }
  }
  return text + decoder.decode();
}

function createTools(config: { executorBaseUrl: string; executionId: string; evidenceToken: string; allowInteraction: boolean }) {
  const { executorBaseUrl: base, executionId, evidenceToken, allowInteraction } = config;
  return {
    search: async (query: string) => apiFetch(
      \`\${base}/tools/search?q=\${encodeURIComponent(query)}&executionId=\${executionId}&evidenceToken=\${encodeURIComponent(evidenceToken)}\`,
    ),
    describe: {
      tool: async (name: string) => apiFetch(
        \`\${base}/tools/describe/\${encodeURIComponent(name)}?executionId=\${executionId}&evidenceToken=\${encodeURIComponent(evidenceToken)}\`,
      ),
    },
    call: async (toolName: string, params: unknown) => apiFetch(\`\${base}/tools/call\`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ tool: toolName, params, executionId, evidenceToken }),
    }),
    done: async (summary: string) => {
      await apiFetch(\`\${base}/tools/done\`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ executionId, evidenceToken, summary }),
      });
      terminateExecution(0);
      throw new Error('executor termination returned unexpectedly');
    },
    executor: {
      sources: {
        list: async () => apiFetch(\`\${base}/sources?executionId=\${executionId}&evidenceToken=\${encodeURIComponent(evidenceToken)}\`),
      },
    },
    elicit: async (opts: { mode?: string; message: string; url?: string; schema?: Record<string, unknown> }) => {
      if (!allowInteraction) {
        throw new Error('executor interaction requires a durable resume owner');
      }
      const res = await apiFetch(\`\${base}/elicit/check\`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ executionId, evidenceToken, ...opts }),
      }) as { status: 'answered'; response: unknown } | { status: 'needs_response' };
      if ((res as { status: string }).status === 'answered') {
        return (res as { response: unknown }).response;
      }
      throw new ElicitationNeeded(executionId, opts);
    },
  };
}

const injectedTools = createTools({
  executorBaseUrl: ${JSON.stringify(executorBaseUrl)},
  executionId: ${JSON.stringify(executionId)},
  evidenceToken: ${JSON.stringify(evidenceToken)},
  allowInteraction: ${JSON.stringify(allowInteraction)},
});

// Catch elicitation throws so we can signal the runner
process.on('uncaughtException', (err: unknown) => {
  if (err instanceof ElicitationNeeded) {
    process.stderr.write(
      ${JSON.stringify(ELICIT_MARKER)} + JSON.stringify({
        executionId: err.executionId,
        request: err.request,
      }) + '\\n',
    );
    process.exitCode = 2;
  } else {
    process.stderr.write(String(err) + '\\n');
    process.exitCode = 1;
  }
});
process.on('unhandledRejection', (reason: unknown) => {
  if (reason instanceof ElicitationNeeded) {
    process.stderr.write(
      ${JSON.stringify(ELICIT_MARKER)} + JSON.stringify({
        executionId: reason.executionId,
        request: reason.request,
      }) + '\\n',
    );
    process.exitCode = 2;
  } else {
    process.stderr.write(String(reason) + '\\n');
    process.exitCode = 1;
  }
});
return injectedTools;
})();
(globalThis as { tools?: unknown }).tools = tools;
`;
}

interface RunResult {
  stdout: string;
  stderr: string;
  exitCode: number;
  sandbox?: SandboxAttestation;
  /** The direct child and its owned stdio have emitted close; not all descendants. */
  closed?: true;
  /** Host subprocess lifecycle failure, independent of guest exit status. */
  failure?: Error;
}

export function executorTempFile(tempDir: string, _executionId: string): string {
  return join(tempDir, `${randomUUID()}.mjs`);
}

function appendCappedOutput(current: string, chunk: Buffer, maxBytes = MAX_SUBPROCESS_OUTPUT_BYTES): string {
  const used = Buffer.byteLength(current, 'utf8');
  if (used >= maxBytes) return current;
  const remaining = maxBytes - used;
  if (chunk.byteLength <= remaining) return current + chunk.toString();
  return current + chunk.subarray(0, remaining).toString() + '\n[truncated]';
}

const FORBIDDEN_SANDBOX_GLOBALS = new Set([
  'fetch',
  'WebSocket',
  'EventSource',
  'XMLHttpRequest',
  'process',
  'require',
  'module',
  'global',
  'globalThis',
  'Function',
  'eval',
  'apiFetch',
  'responseTextLimited',
  'createTools',
  'ElicitationNeeded',
  'terminateExecution',
]);

export function validateSandboxUserCode(code: string, filename = 'sandbox.ts'): void {
  const source = ts.createSourceFile(filename, code, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  const reject = (reason: string): never => {
    throw new Error(`sandbox code rejected: ${reason}`);
  };
  const visit = (node: ts.Node): void => {
    if (
      ts.isImportDeclaration(node) ||
      ts.isImportEqualsDeclaration(node) ||
      (ts.isExportDeclaration(node) && node.moduleSpecifier)
    ) {
      reject('module imports are unavailable; use injected tools');
    }
    if (node.kind === ts.SyntaxKind.ImportKeyword) {
      reject('dynamic import is unavailable; use injected tools');
    }
    if (ts.isIdentifier(node) && FORBIDDEN_SANDBOX_GLOBALS.has(node.text)) {
      reject(`${node.text} is unavailable; use injected tools`);
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
}

type SandboxBackend = 'local' | 'smolvm';

function sandboxBackendFromEnv(): SandboxBackend {
  const raw = (process.env['HSM_EXECUTOR_SANDBOX_BACKEND'] ?? 'local').trim().toLowerCase();
  return raw === 'smolvm' || raw === 'cube' ? 'smolvm' : 'local';
}

export function sandboxSupportsHostTermination(): boolean {
  return sandboxBackendFromEnv() === 'local';
}

function transpileExecutorSource(source: string, fileName: string): string {
  return ts.transpileModule(source, {
    compilerOptions: {
      target: ts.ScriptTarget.ES2022,
      module: ts.ModuleKind.ES2022,
      moduleResolution: ts.ModuleResolutionKind.Bundler,
    },
    fileName,
  }).outputText;
}

export async function closeSmolVmShellSession(_sessionKey: string): Promise<ShellSessionCloseResult> {
  return { ok: true, closed: false };
}

export async function reapSmolVmShellSessions(): Promise<number> {
  return 0;
}

/**
 * Kernel workspace posture for the ordinary executor worker. Defaults to
 * `read-only` so a direct `node:fs` write cannot bypass the governed
 * lease+hashline tool path (bead hsm-executor-sandbox-readonly-writes-1pn);
 * the worker's only sanctioned mutation is the tool API over localhost, whose
 * write runs in the host, not the sandbox. `HSM_EXECUTOR_WORKSPACE_WRITABLE=1`
 * restores the old writable posture as a rollback escape hatch — it re-opens
 * the ungoverned direct-write bypass and is for local development only.
 */
export function resolveWorkspaceProfile(
  env: NodeJS.ProcessEnv,
): 'workspace' | 'read-only' {
  return (env['HSM_EXECUTOR_WORKSPACE_WRITABLE'] ?? '').trim() === '1'
    ? 'workspace'
    : 'read-only';
}

export async function runSubprocess(
  nodeBin: string,
  tempFile: string,
  cwd: string,
  env: NodeJS.ProcessEnv,
  timeout: number,
  terminalSignal?: AbortSignal,
): Promise<RunResult> {
  return new Promise((resolve) => {
    const executableFile = realpathSync(tempFile);
    const workerArgs = [
      '--permission',
      '--no-addons',
      '--disallow-code-generation-from-strings',
      `--allow-fs-read=${executableFile}`,
      executableFile,
    ];
    // All model-authored executor code requires the kernel layer. Unsupported
    // platforms fail closed; the general development opt-out cannot weaken
    // this route or its resume path.
    //
    // The worker's ONLY sanctioned write path is the governed tool API over
    // localhost (the host performs the lease+hashline write, not the sandbox),
    // and Node's `--permission` layer already grants no fs-write. The kernel
    // workspace stays READ-ONLY too, so a direct `node:fs` write cannot bypass
    // hashline collision/lease governance even if the application layer is
    // weakened (bead hsm-executor-sandbox-readonly-writes-1pn). Operators may
    // restore the old writable posture for rollback with
    // HSM_EXECUTOR_WORKSPACE_WRITABLE=1 — that re-opens the ungoverned
    // direct-write bypass and is intended only as an escape hatch.
    const decision = prepareSandboxLaunch({
      executable: nodeBin,
      argv: workerArgs,
      workspaceRoot: cwd,
      entryFile: executableFile,
      profile: resolveWorkspaceProfile(process.env),
    });
    // Deliberately NOT `detached`. A host SIGKILL reaches the complete
    // platform-specific worker boundary:
    //   1. On macOS, sandbox-exec execs Node in place and Node's permission
    //      layer denies child_process.
    //   2. On Linux, this direct child is the trusted seccomp supervisor. Its
    //      confined child arms PR_SET_PDEATHSIG=SIGKILL and rechecks its parent
    //      before installing policy; process-form clone/fork/vfork and
    //      cross-process signals are denied after confinement.
    // Putting the worker in its own process group would also stop it receiving
    // an operator's Ctrl-C via the foreground group, so it would trade an
    // unreachable orphan case for a real interrupt regression. Both platform
    // lifecycles have focused cancellation proofs.
    const linuxConfirmation = decision.attestation.mechanism === 'landlock-seccomp';
    const sandboxProcess = new SandboxProcess(decision, {
      cwd,
      env,
      stdio: linuxConfirmation
        ? ['ignore', 'pipe', 'pipe', 'pipe']
        : ['ignore', 'pipe', 'pipe'],
    });

    const child = sandboxProcess.child;
    let stdout = '';
    let stderr = '';
    let stopCause: 'timeout' | 'terminal' | undefined;
    let settled = false;
    let subprocessError: Error | undefined;
    let cleanupTimer: ReturnType<typeof setTimeout> | undefined;

    const stopAndBoundClosure = () => {
      void sandboxProcess.terminate(1_000);
      cleanupTimer ??= setTimeout(() => {
        if (settled) return;
        // An error/failed kill is not child reaping. Bound observation while
        // keeping missing closure explicit; escaped descendants are not proven.
        child.stdout?.destroy();
        child.stderr?.destroy();
        const attestationPipe = child.stdio[3];
        if (attestationPipe && 'destroy' in attestationPipe) attestationPipe.destroy();
        child.unref();
        finish(false, null);
      }, 1_000);
    };
    const abortForTerminal = () => {
      stopCause ??= 'terminal';
      stopAndBoundClosure();
    };
    if (terminalSignal?.aborted) abortForTerminal();
    else terminalSignal?.addEventListener('abort', abortForTerminal, { once: true });

    const timer = setTimeout(() => {
      stopCause ??= 'timeout';
      stopAndBoundClosure();
    }, timeout);

    child.stdout?.on('data', (chunk: Buffer) => {
      stdout = appendCappedOutput(stdout, chunk);
    });
    child.stderr?.on('data', (chunk: Buffer) => {
      stderr = appendCappedOutput(stderr, chunk);
    });

    child.on('error', (error) => {
      if (settled) return;
      subprocessError ??= error;
      stderr = appendCappedOutput(stderr, Buffer.from(error.message));
      stopAndBoundClosure();
    });

    const finish = (closed: boolean, code: number | null) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      clearTimeout(cleanupTimer);
      terminalSignal?.removeEventListener('abort', abortForTerminal);
      const confirmed = sandboxProcess.sandboxAttestation;
      resolve({
        stdout,
        stderr,
        ...(closed ? { closed: true as const } : {}),
        ...(!closed ? { failure: subprocessError ?? new Error('sandbox subprocess cleanup unconfirmed: close deadline exceeded') }
          : subprocessError ? { failure: subprocessError } : {}),
        exitCode: subprocessError ? 1 : stopCause === 'terminal' ? 0 : stopCause === 'timeout' ? -1 : (code ?? 1),
        ...(confirmed ? { sandbox: confirmed } : {}),
      });
    };
    void sandboxProcess.ready().catch((error: Error) => {
      // A host-directed terminal stop or timeout can close the confirmation pipe
      // before the launcher reports enforcement. Preserve cancellation and
      // closure evidence, while leaving sandbox evidence absent. Actual spawn
      // errors and malformed confirmation remain failures even during a stop.
      const cancelledBeforeConfirmation = stopCause !== undefined
        && error instanceof SandboxStartupError
        && (error.reason === 'closed-before-confirmation' || error.reason === 'confirmation-ended');
      if (!cancelledBeforeConfirmation) subprocessError ??= error;
      if (!settled) stopAndBoundClosure();
    });
    child.on('close', (code) => finish(true, code));
  });
}

export async function executeCode(
  req: ExecuteRequest,
  executorBaseUrl: string,
  evidenceToken: string,
  terminalSignal?: AbortSignal,
  recordSandbox?: (sandbox: SandboxAttestation) => void,
  recordCleanup?: (status: 'confirmed' | 'not_required') => void,
): Promise<ExecuteResult> {
  const executionId = req.executionId ?? `exec-${randomUUID()}`;
  try {
    validateSandboxUserCode(req.code, `${executionId}.ts`);
  } catch {
    recordCleanup?.('not_required');
    return {
      status: 'error',
      executionId,
      error: 'sandbox policy rejected code; use injected tools for external effects',
    };
  }
  const scopedRequest = { ...req, executionId };
  if (sandboxBackendFromEnv() === 'smolvm') {
    recordCleanup?.('not_required');
    return {
      status: 'error',
      executionId,
      error: 'SmolVM execute is disabled because guest termination is not guaranteed',
    };
  }
  return executeCodeLocal(
    scopedRequest,
    executorBaseUrl,
    evidenceToken,
    terminalSignal,
    recordSandbox,
    recordCleanup,
  );
}

async function executeCodeLocal(
  req: ExecuteRequest,
  executorBaseUrl: string,
  evidenceToken: string,
  terminalSignal?: AbortSignal,
  recordSandbox?: (sandbox: SandboxAttestation) => void,
  recordCleanup?: (status: 'confirmed' | 'not_required') => void,
): Promise<ExecuteResult> {
  const executionId = req.executionId ?? `exec-${randomUUID()}`;
  const timeout = req.timeout ?? 30_000;
  const cwd = req.cwd ?? process.cwd();

  // Transpile before entering the permission boundary so the sandbox needs no
  // compiler, module tree, workspace read access, or child process.
  const tempDir = await mkdtemp(join(tmpdir(), 'hsm-executor-'));
  const tempFile = executorTempFile(tempDir, executionId);

  const fullSource = buildPreamble(
    executorBaseUrl,
    executionId,
    evidenceToken,
    req.allowInteraction !== false,
  ) + '\n' + req.code;
  let processClosed = false;
  let operationFailed = false;

  try {
    const executableSource = transpileExecutorSource(fullSource, tempFile);
    await writeFile(tempFile, executableSource, { encoding: 'utf8', mode: 0o600 });

    const result = await runSubprocess(
      process.execPath,
      tempFile,
      cwd,
      buildSandboxEnvironment(process.env, req.env),
      timeout,
      terminalSignal,
    );
    processClosed = result.closed === true;
    if (result.sandbox) recordSandbox?.(result.sandbox);
    if (result.failure) throw result.failure;

    // exitCode 2 = ElicitationNeeded thrown
    if (result.exitCode === 2) {
      const markerLine = result.stderr
        .split('\n')
        .find((l) => l.startsWith(ELICIT_MARKER));

      if (markerLine) {
        try {
          const payload = JSON.parse(markerLine.slice(ELICIT_MARKER.length)) as {
            executionId: string;
            request: {
              mode?: string;
              message: string;
              url?: string;
              schema?: Record<string, unknown>;
            };
          };
          const interaction: ElicitationRequest = {
            executionId: payload.executionId,
            mode: (payload.request.mode ?? 'confirm') as ElicitationRequest['mode'],
            message: payload.request.message,
            url: payload.request.url,
            schema: payload.request.schema,
          };
          return { status: 'waiting_for_interaction', executionId, interaction };
        } catch {
          // Fall through to generic error
        }
      }
    }

    if (result.exitCode === -1) {
      return {
        status: 'error',
        executionId,
        error: `Execution timed out after ${timeout}ms`,
        exitCode: -1,
      };
    }

    if (result.exitCode !== 0) {
      return {
        status: 'error',
        executionId,
        error: result.stderr || `Process exited with code ${result.exitCode}`,
        exitCode: result.exitCode,
      };
    }

    const output = result.stdout + (result.stderr ? '\n[stderr]\n' + result.stderr : '');
    return { status: 'success', executionId, output };
  } catch (error) {
    operationFailed = true;
    throw error;
  } finally {
    try {
      await rm(tempDir, { recursive: true, force: true });
      if (processClosed) recordCleanup?.('confirmed');
    } catch (cleanupError) {
      // Preserve an existing operation/observer failure; missing cleanup
      // attestation still forces reconciliation at the governed boundary.
      if (!operationFailed) throw cleanupError;
    }
  }
}

export async function runShellInSmolVm(_req: ShellRunRequest): Promise<ShellRunResult> {
  const error = 'SmolVM shell execution is disabled until VM ownership and termination are guaranteed';
  return { ok: false, stdout: '', stderr: error, exitCode: 1, error };
}
