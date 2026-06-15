/**
 * TypeScript sandbox runner.
 *
 * Prepends a preamble that injects `tools` as a global, writes the combined
 * source to a temp file, and runs it with tsx.  If the code calls
 * tools.elicit() for the first time the subprocess exits non-zero with a
 * special marker line on stderr — the runner detects this and returns
 * `waiting_for_interaction` instead of an error.
 */

import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { writeFile, unlink, mkdir } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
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

const __filename = fileURLToPath(import.meta.url);
const __dirname = dirname(__filename);

/** Marker printed to stderr when ElicitationNeeded is thrown. */
const ELICIT_MARKER = '__HSM_ELICITATION_NEEDED__:';
const MAX_SUBPROCESS_OUTPUT_BYTES = Math.max(
  1024,
  Number.parseInt(process.env['HSM_EXECUTOR_MAX_OUTPUT_BYTES'] ?? '1048576', 10) || 1_048_576,
);

function buildPreamble(executorBaseUrl: string, executionId: string): string {
  return `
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

function createTools(config: { executorBaseUrl: string; executionId: string }) {
  const { executorBaseUrl: base, executionId } = config;
  return {
    search: async (query: string) => apiFetch(
      \`\${base}/tools/search?q=\${encodeURIComponent(query)}&executionId=\${executionId}\`,
    ),
    describe: {
      tool: async (name: string) => apiFetch(
        \`\${base}/tools/describe/\${encodeURIComponent(name)}?executionId=\${executionId}\`,
      ),
    },
    call: async (toolName: string, params: unknown) => apiFetch(\`\${base}/tools/call\`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ tool: toolName, params, executionId }),
    }),
    executor: {
      sources: {
        list: async () => apiFetch(\`\${base}/sources?executionId=\${executionId}\`),
      },
    },
    elicit: async (opts: { mode?: string; message: string; url?: string; schema?: Record<string, unknown> }) => {
      const res = await apiFetch(\`\${base}/elicit/check\`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ executionId, ...opts }),
      }) as { status: 'answered'; response: unknown } | { status: 'needs_response' };
      if ((res as { status: string }).status === 'answered') {
        return (res as { response: unknown }).response;
      }
      throw new ElicitationNeeded(executionId, opts);
    },
  };
}

const tools = createTools({
  executorBaseUrl: ${JSON.stringify(executorBaseUrl)},
  executionId: ${JSON.stringify(executionId)},
});
(globalThis as { tools?: unknown }).tools = tools;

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
`;
}

interface RunResult {
  stdout: string;
  stderr: string;
  exitCode: number;
}

function appendCappedOutput(current: string, chunk: Buffer, maxBytes = MAX_SUBPROCESS_OUTPUT_BYTES): string {
  const used = Buffer.byteLength(current, 'utf8');
  if (used >= maxBytes) return current;
  const remaining = maxBytes - used;
  if (chunk.byteLength <= remaining) return current + chunk.toString();
  return current + chunk.subarray(0, remaining).toString() + '\n[truncated]';
}

type SandboxBackend = 'local' | 'smolvm';

function sandboxBackendFromEnv(): SandboxBackend {
  const raw = (process.env['HSM_EXECUTOR_SANDBOX_BACKEND'] ?? 'local').trim().toLowerCase();
  return raw === 'smolvm' || raw === 'cube' ? 'smolvm' : 'local';
}

interface SmolVmRuntimeConfig {
  pythonBin: string;
  backend?: string;
  homeDir: string;
}

interface SmolVmShellLease {
  vmId: string;
  expiresAtMs: number;
  cfgKey: string;
}

const smolvmShellLeases = new Map<string, SmolVmShellLease>();

function firstExistingPath(candidates: Array<string | undefined>): string | undefined {
  for (const candidate of candidates) {
    const trimmed = candidate?.trim();
    if (trimmed && existsSync(trimmed)) return trimmed;
  }
  return undefined;
}

function defaultSmolVmPythonBin(): string {
  const home = process.env['HOME']?.trim();
  const bundledCodexPython = home
    ? join(home, '.cache', 'codex-runtimes', 'codex-primary-runtime', 'dependencies', 'python', 'bin', 'python3')
    : undefined;
  return firstExistingPath([
    bundledCodexPython,
    '/opt/homebrew/bin/python3',
    '/usr/local/bin/python3',
    '/usr/bin/python3',
  ]) ?? 'python3';
}

function resolveSmolVmRuntimeConfig(envInput?: Record<string, string>): SmolVmRuntimeConfig {
  const env = envInput ?? {};
  const pythonBin =
    env['HSM_SMOLVM_PYTHON_BIN'] ??
    process.env['HSM_SMOLVM_PYTHON_BIN'] ??
    defaultSmolVmPythonBin();
  const backend =
    env['HSM_SMOLVM_BACKEND'] ??
    env['SMOLVM_BACKEND'] ??
    process.env['HSM_SMOLVM_BACKEND'] ??
    process.env['SMOLVM_BACKEND'];
  const homeDir =
    env['HSM_SMOLVM_HOME'] ??
    env['SMOLVM_HOME'] ??
    process.env['HSM_SMOLVM_HOME'] ??
    process.env['SMOLVM_HOME'] ??
    join(tmpdir(), 'hsm-smolvm-home');
  return {
    pythonBin: pythonBin.trim() || 'python3',
    backend: backend?.trim() || undefined,
    homeDir: homeDir.trim() || join(tmpdir(), 'hsm-smolvm-home'),
  };
}

function normalizeLeaseKey(raw: string): string {
  const trimmed = raw.trim();
  return trimmed.length > 512 ? trimmed.slice(0, 512) : trimmed;
}

function defaultSmolVmSessionTtlMs(): number {
  const raw = process.env['HSM_SMOLVM_SESSION_TTL_MS'] ?? process.env['HSM_CUBE_SESSION_TTL_MS'] ?? '';
  const parsed = Number(raw);
  if (Number.isFinite(parsed) && parsed > 0) return Math.floor(parsed);
  return 10 * 60_000;
}

function cfgKey(cfg: SmolVmRuntimeConfig): string {
  return `${cfg.pythonBin}::${cfg.backend ?? ''}::${cfg.homeDir}`;
}

function shellQuote(value: string): string {
  return `'${value.replace(/'/g, `'\"'\"'`)}'`;
}

function shellExportSnippet(envInput?: Record<string, string>): string {
  const env = envInput ?? {};
  const exports: string[] = [];
  for (const [key, value] of Object.entries(env)) {
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) continue;
    exports.push(`export ${key}=${shellQuote(value)};`);
  }
  return exports.join(' ');
}

function composeGuestCommand(command: string, cwd?: string, envInput?: Record<string, string>): string {
  const parts: string[] = [];
  const exports = shellExportSnippet(envInput);
  if (exports) parts.push(exports);
  if (cwd) parts.push(`cd ${shellQuote('/workspace')};`);
  parts.push(command);
  return parts.join(' ');
}

function guestReachableExecutorBaseUrl(executorBaseUrl: string): string {
  const override = process.env['HSM_EXECUTOR_GUEST_BASE_URL']?.trim();
  if (override) return override.replace(/\/$/, '');
  try {
    const url = new URL(executorBaseUrl);
    if (url.hostname === '127.0.0.1' || url.hostname === 'localhost') {
      // Inference: most local VM NAT setups expose the host on 10.0.2.2.
      url.hostname = '10.0.2.2';
    }
    return url.toString().replace(/\/$/, '');
  } catch {
    return executorBaseUrl.replace(/\/$/, '');
  }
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

function smolVmPythonScript(): string {
  return `
import base64
import json
import os
import sys

payload = json.loads(base64.b64decode(os.environ["HSM_SMOLVM_PAYLOAD_B64"]).decode("utf-8"))

try:
    from smolvm import SmolVM
except Exception as exc:
    sys.stdout.write(json.dumps({"ok": False, "error": f"failed to import smolvm: {exc}"}))
    sys.exit(0)

backend = payload.get("backend")
if backend:
    os.environ["SMOLVM_BACKEND"] = backend

def emit(obj):
    sys.stdout.write(json.dumps(obj))
    sys.exit(0)

def normalize_result(res):
    stdout = getattr(res, "stdout", getattr(res, "output", "")) or ""
    stderr = getattr(res, "stderr", "") or ""
    exit_code = getattr(res, "exit_code", getattr(res, "returncode", 0))
    try:
        exit_code = int(exit_code or 0)
    except Exception:
        exit_code = 0
    return {"stdout": str(stdout), "stderr": str(stderr), "exitCode": exit_code}

action = payload.get("action")
if action == "close_vm":
    vm = SmolVM.from_id(payload["vmId"])
    if hasattr(vm, "stop"):
        vm.stop()
    elif hasattr(vm, "close"):
        vm.close()
    emit({"ok": True, "closed": True})

mounts = payload.get("mounts") or None
vm_id = payload.get("vmId")
vm_kwargs = {}
if mounts:
    vm_kwargs["mounts"] = mounts

vm = SmolVM.from_id(vm_id) if vm_id else SmolVM(**vm_kwargs)
if not vm_id and hasattr(vm, "start"):
    vm.start()

result = vm.run(payload["command"])
emit({
    "ok": True,
    "vmId": getattr(vm, "id", vm_id),
    **normalize_result(result),
})
`;
}

async function runSmolVmAction(
  cfg: SmolVmRuntimeConfig,
  payload: Record<string, unknown>,
  timeoutMs: number,
): Promise<Record<string, unknown>> {
  const encoded = Buffer.from(JSON.stringify(payload), 'utf8').toString('base64');
  return new Promise((resolve, reject) => {
    const child = spawn(cfg.pythonBin, ['-c', smolVmPythonScript()], {
      env: {
        ...process.env,
        HOME: cfg.homeDir,
        HSM_SMOLVM_PAYLOAD_B64: encoded,
        SMOLVM_HOME: cfg.homeDir,
        ...(cfg.backend ? { SMOLVM_BACKEND: cfg.backend } : {}),
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    });

    let stdout = '';
    let stderr = '';
    let timedOut = false;

    const timer = setTimeout(() => {
      timedOut = true;
      child.kill('SIGTERM');
    }, timeoutMs);

    child.stdout?.on('data', (chunk: Buffer) => {
      stdout = appendCappedOutput(stdout, chunk);
    });
    child.stderr?.on('data', (chunk: Buffer) => {
      stderr = appendCappedOutput(stderr, chunk);
    });

    child.on('error', reject);
    child.on('close', (code) => {
      clearTimeout(timer);
      if (timedOut) {
        reject(new Error(`SmolVM action timed out after ${timeoutMs}ms`));
        return;
      }
      if (code !== 0 && !stdout.trim()) {
        reject(new Error(stderr.trim() || `SmolVM python exited with code ${code ?? 1}`));
        return;
      }
      try {
        resolve(JSON.parse(stdout));
      } catch {
        reject(new Error(stderr.trim() || stdout.trim() || 'invalid SmolVM response'));
      }
    });
  });
}

async function closeLeaseByKey(sessionKey: string): Promise<boolean> {
  const key = normalizeLeaseKey(sessionKey);
  const existing = smolvmShellLeases.get(key);
  if (!existing) return false;
  smolvmShellLeases.delete(key);
  const cfg = resolveSmolVmRuntimeConfig();
  await runSmolVmAction(cfg, { action: 'close_vm', vmId: existing.vmId }, 30_000).catch(() => {});
  return true;
}

export async function closeSmolVmShellSession(sessionKey: string): Promise<ShellSessionCloseResult> {
  const key = normalizeLeaseKey(sessionKey);
  try {
    const closed = await closeLeaseByKey(key);
    return { ok: true, closed };
  } catch (err) {
    return {
      ok: false,
      closed: false,
      error: err instanceof Error ? err.message : String(err),
    };
  }
}

export async function reapSmolVmShellSessions(): Promise<number> {
  const now = Date.now();
  const keys: string[] = [];
  for (const [key, lease] of smolvmShellLeases.entries()) {
    if (lease.expiresAtMs <= now) keys.push(key);
  }
  for (const key of keys) {
    await closeLeaseByKey(key);
  }
  return keys.length;
}

async function runSubprocess(
  tsxBin: string,
  tempFile: string,
  cwd: string,
  env: NodeJS.ProcessEnv,
  timeout: number,
): Promise<RunResult> {
  return new Promise((resolve) => {
    const child = spawn(tsxBin, [tempFile], {
      cwd,
      env,
      stdio: ['ignore', 'pipe', 'pipe'],
    });

    let stdout = '';
    let stderr = '';
    let timedOut = false;

    const timer = setTimeout(() => {
      timedOut = true;
      child.kill('SIGTERM');
    }, timeout);

    child.stdout?.on('data', (chunk: Buffer) => {
      stdout = appendCappedOutput(stdout, chunk);
    });
    child.stderr?.on('data', (chunk: Buffer) => {
      stderr = appendCappedOutput(stderr, chunk);
    });

    child.on('close', (code) => {
      clearTimeout(timer);
      resolve({
        stdout,
        stderr,
        exitCode: timedOut ? -1 : (code ?? 1),
      });
    });
  });
}

export async function executeCode(
  req: ExecuteRequest,
  executorBaseUrl: string,
): Promise<ExecuteResult> {
  if (sandboxBackendFromEnv() === 'smolvm') {
    return executeCodeViaSmolVm(req, executorBaseUrl);
  }
  return executeCodeLocal(req, executorBaseUrl);
}

async function executeCodeLocal(
  req: ExecuteRequest,
  executorBaseUrl: string,
): Promise<ExecuteResult> {
  const executionId = req.executionId ?? `exec-${randomUUID()}`;
  const timeout = req.timeout ?? 30_000;
  const cwd = req.cwd ?? process.cwd();

  // Locate tsx binary relative to executor package
  const tsxBin = resolve(__dirname, '../node_modules/.bin/tsx');

  // Write combined source to temp file
  const tempDir = join(tmpdir(), 'hsm-executor');
  await mkdir(tempDir, { recursive: true });
  const tempFile = join(tempDir, `${executionId}.ts`);

  const fullSource = buildPreamble(executorBaseUrl, executionId) + '\n' + req.code;

  try {
    await writeFile(tempFile, fullSource, 'utf8');

    const result = await runSubprocess(
      tsxBin,
      tempFile,
      cwd,
      { ...process.env, ...(req.env ?? {}) },
      timeout,
    );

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
  } finally {
    await unlink(tempFile).catch(() => {});
  }
}

async function executeCodeViaSmolVm(
  req: ExecuteRequest,
  executorBaseUrl: string,
): Promise<ExecuteResult> {
  const executionId = req.executionId ?? `exec-${randomUUID()}`;
  const timeout = req.timeout ?? 30_000;
  const cwd = req.cwd ?? process.cwd();
  const guestBase = guestReachableExecutorBaseUrl(executorBaseUrl);
  const fullSource = buildPreamble(guestBase, executionId) + '\n' + req.code;
  const transpiled = transpileExecutorSource(fullSource, `${executionId}.ts`);
  const encoded = Buffer.from(transpiled, 'utf8').toString('base64');
  const guestWorkdir = '/tmp/hsm-exec-workspace';
  const guestFile = `${guestWorkdir}/__hsm_exec__.mjs`;
  const command = [
    'if ! command -v node >/dev/null 2>&1; then echo "node is required inside the SmolVM guest" >&2; exit 127; fi',
    'if ! command -v python3 >/dev/null 2>&1; then echo "python3 is required inside the SmolVM guest" >&2; exit 127; fi',
    `workdir=${shellQuote(guestWorkdir)}`,
    'rm -rf "$workdir"',
    'mkdir -p "$workdir"',
    'if [ -d /workspace ]; then cp -R /workspace/. "$workdir"/; fi',
    'python3 - <<\'PY\'',
    'import base64, os, pathlib',
    'path = pathlib.Path(os.environ["HSM_EXECUTOR_GUEST_FILE"])',
    'path.write_text(base64.b64decode(os.environ["HSM_EXECUTOR_JS_B64"]).decode("utf-8"))',
    'PY',
    'cd "$workdir"',
    'node "$HSM_EXECUTOR_GUEST_FILE"',
  ].join('\n');

  const shellResult = await runShellInSmolVm({
    command,
    cwd,
    timeoutMs: timeout,
    env: {
      ...(req.env ?? {}),
      HSM_EXECUTOR_JS_B64: encoded,
      HSM_EXECUTOR_GUEST_FILE: guestFile,
    },
  });

  if (!shellResult.ok && shellResult.exitCode === 127) {
    return {
      status: 'error',
      executionId,
      error: shellResult.stderr || shellResult.error || 'guest runtime prerequisites missing',
      exitCode: shellResult.exitCode,
    };
  }

  if (shellResult.exitCode === -1) {
    return {
      status: 'error',
      executionId,
      error: `Execution timed out after ${timeout}ms`,
      exitCode: -1,
    };
  }

  if (shellResult.exitCode === 2) {
    const markerLine = shellResult.stderr
      .split('\n')
      .find((line) => line.startsWith(ELICIT_MARKER));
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
        // Fall through to generic error handling.
      }
    }
  }

  if (shellResult.exitCode !== 0) {
    return {
      status: 'error',
      executionId,
      error: shellResult.stderr || shellResult.error || `Process exited with code ${shellResult.exitCode}`,
      exitCode: shellResult.exitCode,
    };
  }

  const output = shellResult.stdout + (shellResult.stderr ? '\n[stderr]\n' + shellResult.stderr : '');
  return { status: 'success', executionId, output };
}

export async function runShellInSmolVm(req: ShellRunRequest): Promise<ShellRunResult> {
  const timeoutMs = req.timeoutMs ?? 30_000;
  if (!req.command || !req.command.trim()) {
    return { ok: false, stdout: '', stderr: '', exitCode: 1, error: 'command is required' };
  }
  const cfg = resolveSmolVmRuntimeConfig(req.env);
  const sessionKey = (req.sessionKey ?? '').trim();
  const leaseTtlMsRaw = req.keepAliveMs ?? defaultSmolVmSessionTtlMs();
  const leaseTtlMs = Number.isFinite(Number(leaseTtlMsRaw)) && Number(leaseTtlMsRaw) > 0
    ? Math.floor(Number(leaseTtlMsRaw))
    : defaultSmolVmSessionTtlMs();
  let leasedKey: string | null = null;
  const mountPath = req.cwd ? resolve(req.cwd) : undefined;
  const mounts = mountPath ? [`${mountPath}:/workspace`] : undefined;
  try {
    let vmId: string | undefined;
    if (sessionKey) {
      leasedKey = normalizeLeaseKey(sessionKey);
      const existing = smolvmShellLeases.get(leasedKey);
      const currentCfgKey = cfgKey(cfg);
      if (
        existing &&
        existing.expiresAtMs > Date.now() &&
        existing.cfgKey === currentCfgKey
      ) {
        vmId = existing.vmId;
      } else {
        if (existing) {
          await closeLeaseByKey(leasedKey);
        }
      }
    }

    const payload = await runSmolVmAction(
      cfg,
      {
        action: 'run_command',
        vmId,
        mounts,
        backend: cfg.backend,
        command: composeGuestCommand(req.command, mountPath, req.env),
      },
      timeoutMs + 5_000,
    );
    const ok = payload.ok === true;
    const stdout = typeof payload.stdout === 'string' ? payload.stdout : '';
    const stderr = typeof payload.stderr === 'string' ? payload.stderr : '';
    const exitCode = Number.isFinite(Number(payload.exitCode)) ? Number(payload.exitCode) : 0;
    const nextVmId = typeof payload.vmId === 'string' ? payload.vmId : vmId;
    if (leasedKey) {
      if (ok && nextVmId) {
        smolvmShellLeases.set(leasedKey, {
          vmId: nextVmId,
          expiresAtMs: Date.now() + leaseTtlMs,
          cfgKey: cfgKey(cfg),
        });
      } else {
        await closeLeaseByKey(leasedKey);
      }
    }
    if (!ok) {
      const error = typeof payload.error === 'string' ? payload.error : 'SmolVM execution failed';
      return { ok: false, stdout, stderr: stderr || error, exitCode: exitCode || 1, error };
    }
    return { ok: exitCode === 0, stdout, stderr, exitCode };
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    if (leasedKey) {
      await closeLeaseByKey(leasedKey);
    }
    return { ok: false, stdout: '', stderr: msg, exitCode: 1, error: msg };
  }
}
