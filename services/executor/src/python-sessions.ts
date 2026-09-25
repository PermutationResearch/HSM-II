import { randomUUID } from 'node:crypto';
import { spawn, spawnSync, type ChildProcess } from 'node:child_process';
import { existsSync, realpathSync, statSync } from 'node:fs';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

import { ExecutionEvidenceStore } from './execution-evidence.js';
import type { ExecutionFacts } from './execution-outcome.js';
import {
  KernelJudgeClient,
  classifyUnexpectedKernelStop,
  type KernelJudge,
  type KernelStopClassification,
} from './kernel-judge.js';
import {
  resolveKernelSandbox,
  type KernelSandboxDecision,
  type KernelSandboxRequest,
  type SandboxAttestation,
} from './kernel-sandbox.js';

const DEFAULT_IDLE_MS = 10 * 60 * 1000;
const DEFAULT_TIMEOUT_MS = 30_000;
const DEFAULT_OUTPUT_BYTES = 64 * 1024;
const MAX_OUTPUT_BYTES = 1024 * 1024;
const MAX_PROTOCOL_BYTES = MAX_OUTPUT_BYTES * 2;

const PYTHON_RUNTIME = String.raw`
import ast
import contextlib
import io
import json
import os
import sys
import traceback

protocol_fd = int(os.environ["HSM_PYTHON_PROTOCOL_FD"])

class BoundedText(io.TextIOBase):
    def __init__(self, limit):
        self.limit = limit
        self.parts = []
        self.used = 0
        self.truncated = False

    def writable(self):
        return True

    def write(self, value):
        text = str(value)
        encoded = text.encode("utf-8", "replace")
        room = max(0, self.limit - self.used)
        if room:
            chunk = encoded[:room]
            while chunk:
                try:
                    decoded = chunk.decode("utf-8")
                    break
                except UnicodeDecodeError:
                    chunk = chunk[:-1]
            else:
                decoded = ""
            self.parts.append(decoded)
            self.used += len(chunk)
        if len(encoded) > room:
            self.truncated = True
        return len(text)

    def value(self):
        return "".join(self.parts)

scope = {"__name__": "__hsm_python_session__"}

for raw in sys.stdin.buffer:
    try:
        request = json.loads(raw.decode("utf-8"))
        cell_id = request["cellId"]
        source = request["code"]
        output = BoundedText(int(request["maxOutputBytes"]))
        error = None
        ok = True
        try:
            tree = ast.parse(source, "<hsm-python-cell>", "exec")
            with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
                if tree.body and isinstance(tree.body[-1], ast.Expr):
                    prefix = ast.Module(body=tree.body[:-1], type_ignores=[])
                    if prefix.body:
                        exec(compile(prefix, "<hsm-python-cell>", "exec"), scope, scope)
                    value = eval(compile(ast.Expression(tree.body[-1].value), "<hsm-python-cell>", "eval"), scope, scope)
                    scope["_"] = value
                    if value is not None:
                        print(repr(value))
                else:
                    exec(compile(tree, "<hsm-python-cell>", "exec"), scope, scope)
        except BaseException as exc:
            ok = False
            error = (type(exc).__name__ + ": " + str(exc))[:1024]
            traceback.print_exc(file=output)
        response = {
            "cellId": cell_id,
            "ok": ok,
            "output": output.value(),
            "truncated": output.truncated,
            "error": error,
        }
    except BaseException as exc:
        response = {
            "cellId": None,
            "ok": False,
            "output": "",
            "truncated": False,
            "error": (type(exc).__name__ + ": " + str(exc))[:1024],
        }
    os.write(protocol_fd, (json.dumps(response, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8"))
`;

export interface PythonSessionResult {
  cellId: number;
  ok: boolean;
  output: string;
  truncated: boolean;
  error?: string;
  executionId?: string;
  executionEvidence?: ExecutionFacts;
}

export interface CreatedPythonSession {
  sessionId: string;
  sandbox: SandboxAttestation;
  outputLimitBytes: number;
}

export interface PythonSessionInspection extends CreatedPythonSession {
  createdAt: number;
  lastUsed: number;
  executionCount: number;
  closed: boolean;
}

interface PythonSessionHost {
  readonly sandbox: SandboxAttestation;
  execute(cellId: number, code: string, maxOutputBytes: number, timeoutMs: number): Promise<PythonSessionResult>;
  close(): Promise<boolean>;
}

interface Session {
  id: string;
  host: PythonSessionHost;
  createdAt: number;
  lastUsed: number;
  executionCount: number;
  tail: Promise<void>;
}

export interface PersistentPythonSessionOptions {
  idleMs?: number;
  executionTimeoutMs?: number;
  maxOutputBytes?: number;
  pythonBin?: string;
  /** Dependency seam for kernel-boundary tests; production callers omit it. */
  kernelSandboxResolver?: (request: KernelSandboxRequest) => KernelSandboxDecision;
  /** Host-side bounded classifier; production defaults to Open JEV then pinned. */
  judge?: KernelJudge;
  /** Reusable per-cell evidence store; primarily a test/host integration seam. */
  evidenceStore?: ExecutionEvidenceStore;
}

export interface PythonSessionFailureDetails {
  stop?: KernelStopClassification;
  executionId?: string;
  executionEvidence?: ExecutionFacts;
}

export class PythonSessionError extends Error {
  readonly stop?: KernelStopClassification;
  readonly executionId?: string;
  readonly executionEvidence?: ExecutionFacts;

  constructor(message: string, details: PythonSessionFailureDetails = {}) {
    super(message);
    this.name = 'PythonSessionError';
    this.stop = details.stop;
    this.executionId = details.executionId;
    this.executionEvidence = details.executionEvidence;
  }
}

export class PersistentPythonSessionRegistry {
  private readonly sessions = new Map<string, Session>();
  private readonly idleMs: number;
  private readonly executionTimeoutMs: number;
  private readonly maxOutputBytes: number;
  private readonly pythonBin: string;
  private readonly sandboxResolver: (request: KernelSandboxRequest) => KernelSandboxDecision;
  private readonly judge: KernelJudge;
  private readonly evidence: ExecutionEvidenceStore;

  constructor(options: PersistentPythonSessionOptions = {}) {
    this.idleMs = boundedPositive(options.idleMs, DEFAULT_IDLE_MS, 24 * 60 * 60 * 1000, 'idleMs');
    this.executionTimeoutMs = boundedPositive(
      options.executionTimeoutMs,
      DEFAULT_TIMEOUT_MS,
      5 * 60 * 1000,
      'executionTimeoutMs',
    );
    this.maxOutputBytes = boundedPositive(
      options.maxOutputBytes,
      DEFAULT_OUTPUT_BYTES,
      MAX_OUTPUT_BYTES,
      'maxOutputBytes',
    );
    this.pythonBin = resolvePythonBin(options.pythonBin);
    this.sandboxResolver = options.kernelSandboxResolver ?? resolveKernelSandbox;
    this.judge = options.judge ?? KernelJudgeClient.fromEnv();
    this.evidence = options.evidenceStore ?? new ExecutionEvidenceStore();
  }

  async create(workspaceRoot: string): Promise<CreatedPythonSession> {
    const root = realpathSync(workspaceRoot);
    if (!statSync(root).isDirectory()) throw new PythonSessionError('Python workspace must be a directory');
    const host = await PythonProcessHost.create(root, this.pythonBin, this.sandboxResolver, this.judge);
    const now = Date.now();
    const id = randomUUID();
    this.sessions.set(id, {
      id,
      host,
      createdAt: now,
      lastUsed: now,
      executionCount: 0,
      tail: Promise.resolve(),
    });
    return { sessionId: id, sandbox: host.sandbox, outputLimitBytes: this.maxOutputBytes };
  }

  execute(id: string, code: string): Promise<PythonSessionResult> {
    if (typeof code !== 'string' || !code.trim()) {
      return Promise.reject(new PythonSessionError('Python cell code is required'));
    }
    const session = this.require(id);
    const cellId = session.executionCount + 1;
    session.executionCount = cellId;
    session.lastUsed = Date.now();
    const run = session.tail.then(async () => {
      const executionId = `python:${session.id}:${cellId}`;
      const scope = this.evidence.begin(executionId, null, session.host.sandbox);
      try {
        const result = await session.host.execute(
          cellId,
          code,
          this.maxOutputBytes,
          this.executionTimeoutMs,
        );
        const evidence = this.evidence.finish(executionId, scope.token, {
          outcome: { status: result.ok ? 'succeeded' : 'failed' },
          cleanup: 'not_required',
          phase: 'finished',
        });
        return {
          ...result,
          executionId,
          executionEvidence: executionFacts(evidence),
        };
      } catch (error) {
        const failure = error instanceof PythonSessionError
          ? error
          : new PythonSessionError(error instanceof Error ? error.message : String(error));
        if (failure.stop) {
          try {
            this.evidence.recordJudgeReceipt(executionId, scope.token, failure.stop.judge);
          } catch {
            // The terminal evidence below remains fail-closed if a receipt
            // cannot be retained (for example, due to a prior seal race).
          }
        }
        let evidence: ExecutionFacts;
        try {
          evidence = executionFacts(this.evidence.interrupt(executionId, scope.token));
        } catch {
          evidence = {
            schema: 'hsm.executor_execution_evidence.v2',
            outcome: { status: 'unknown' },
            cleanup: 'unconfirmed',
            phase: 'finished',
          };
        }
        throw new PythonSessionError(failure.message, {
          stop: failure.stop,
          executionId,
          executionEvidence: evidence,
        });
      }
    });
    session.tail = run.then(
      () => { session.lastUsed = Date.now(); },
      () => { session.lastUsed = Date.now(); },
    );
    return run;
  }

  inspect(id: string): PythonSessionInspection {
    const session = this.require(id);
    return {
      sessionId: id,
      sandbox: session.host.sandbox,
      outputLimitBytes: this.maxOutputBytes,
      createdAt: session.createdAt,
      lastUsed: session.lastUsed,
      executionCount: session.executionCount,
      closed: false,
    };
  }

  async close(id: string): Promise<boolean> {
    const session = this.sessions.get(id);
    if (!session) return false;
    this.sessions.delete(id);
    await session.tail;
    return session.host.close();
  }

  async closeAll(): Promise<void> {
    await Promise.all([...this.sessions.keys()].map((id) => this.close(id)));
  }

  async sweepIdle(now = Date.now()): Promise<number> {
    const expired = [...this.sessions.values()]
      .filter((session) => now - session.lastUsed >= this.idleMs)
      .map((session) => session.id);
    await Promise.all(expired.map((id) => this.close(id)));
    return expired.length;
  }

  private require(id: string): Session {
    const session = this.sessions.get(id);
    if (!session) throw new PythonSessionError(`unknown Python session: ${id}`);
    return session;
  }
}

class PythonProcessHost implements PythonSessionHost {
  readonly sandbox: SandboxAttestation;
  private readonly child: ChildProcess;
  private readonly tempDir: string;
  private buffer = Buffer.alloc(0);
  private waiter?: { resolve: (line: Buffer) => void; reject: (error: Error) => void };
  private failure: Error | undefined;
  private ended = false;
  private closeRequested = false;
  private stopObservation?: {
    reasonCode: 'host_failure';
    exitCode?: number | null;
    signal?: string | null;
  };
  private readonly closed: Promise<void>;
  private resolveClosed!: () => void;

  private constructor(
    child: ChildProcess,
    tempDir: string,
    sandbox: SandboxAttestation,
    private readonly judge: KernelJudge,
  ) {
    this.child = child;
    this.tempDir = tempDir;
    this.sandbox = sandbox;
    this.closed = new Promise((resolve) => { this.resolveClosed = resolve; });
    const responseFd = sandbox.mechanism === 'landlock-seccomp' ? 4 : 3;
    child.stdio[responseFd]?.on('data', (chunk: Buffer) => this.onProtocolData(chunk));
    child.on('error', (error) => {
      if (!this.closeRequested) this.stopObservation = { reasonCode: 'host_failure' };
      this.fail(new PythonSessionError(`Python host failed: ${error.message}`));
    });
    child.on('close', (code, signal) => {
      this.ended = true;
      this.resolveClosed();
      if (!this.failure && !this.closeRequested) {
        this.stopObservation = { reasonCode: 'host_failure', exitCode: code, signal };
        this.fail(new PythonSessionError('Python host closed unexpectedly'));
      }
    });
  }

  static async create(
    workspaceRoot: string,
    pythonBin: string,
    sandboxResolver: (request: KernelSandboxRequest) => KernelSandboxDecision,
    judge: KernelJudge,
  ): Promise<PythonProcessHost> {
    const tempDir = await mkdtemp(join(tmpdir(), 'hsm-python-session-'));
    const runtimeFile = join(tempDir, 'runtime.py');
    await writeFile(runtimeFile, PYTHON_RUNTIME, { encoding: 'utf8', mode: 0o600 });
    const runtimeReadRoots = pythonRuntimeRoots(pythonBin);
    let decision: KernelSandboxDecision;
    try {
      decision = sandboxResolver({
        nodeBin: pythonBin,
        workerArgs: ['-I', '-B', '-u', runtimeFile],
        workspaceRoot,
        entryFile: runtimeFile,
        profile: 'python',
        unsandboxedOptOut: false,
        attestationFd: process.platform === 'linux' ? 3 : undefined,
        runtimeReadRoots,
      });
    } catch (error) {
      await rm(tempDir, { recursive: true, force: true });
      throw error;
    }
    const linuxConfirmation = decision.attestation.mechanism === 'landlock-seccomp';
    const responseFd = linuxConfirmation ? 4 : 3;
    const child = spawn(decision.command, decision.args, {
      cwd: workspaceRoot,
      env: {
        PATH: dirname(pythonBin),
        PYTHONUNBUFFERED: '1',
        PYTHONDONTWRITEBYTECODE: '1',
        HSM_PYTHON_PROTOCOL_FD: String(responseFd),
      },
      // Raw writes from a cell to stdout/stderr are never parsed as protocol.
      // The cell still shares this interpreter and can access its descriptors;
      // this pipe is transport separation, not an attestation boundary.
      stdio: linuxConfirmation
        ? ['pipe', 'ignore', 'ignore', 'pipe', 'pipe']
        : ['pipe', 'ignore', 'ignore', 'pipe'],
    });
    try {
      await confirmSpawn(child, linuxConfirmation);
      return new PythonProcessHost(child, tempDir, decision.attestation, judge);
    } catch (error) {
      child.kill('SIGKILL');
      await rm(tempDir, { recursive: true, force: true });
      throw error;
    }
  }

  async execute(
    cellId: number,
    code: string,
    maxOutputBytes: number,
    timeoutMs: number,
  ): Promise<PythonSessionResult> {
    if (this.failure) throw await this.withStopClassification(this.failure);
    this.child.stdin?.write(`${JSON.stringify({ cellId, code, maxOutputBytes })}\n`);
    let timer: NodeJS.Timeout | undefined;
    const timeout = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new PythonSessionError(`Python cell timed out after ${timeoutMs}ms`)), timeoutMs);
      timer.unref();
    });
    try {
      const line = await Promise.race([this.nextLine(), timeout]);
      const decoded = JSON.parse(line.toString('utf8')) as PythonSessionResult;
      if (decoded.cellId !== cellId || typeof decoded.ok !== 'boolean' || typeof decoded.output !== 'string') {
        throw new PythonSessionError('Python host returned an invalid response');
      }
      if (Buffer.byteLength(decoded.output, 'utf8') > maxOutputBytes) {
        throw new PythonSessionError('Python host exceeded its output limit');
      }
      if (!decoded.error) delete decoded.error;
      return decoded;
    } catch (error) {
      if (error instanceof PythonSessionError && error.message.includes('timed out')) await this.close();
      throw await this.withStopClassification(error);
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  async close(): Promise<boolean> {
    this.closeRequested = true;
    if (!this.ended) this.child.kill('SIGKILL');
    await Promise.race([
      this.closed,
      new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, 2_000);
        timer.unref();
      }),
    ]);
    if (!this.failure) this.fail(new PythonSessionError('Python host closed'));
    await rm(this.tempDir, { recursive: true, force: true });
    return this.ended;
  }

  private nextLine(): Promise<Buffer> {
    if (this.failure) return Promise.reject(this.failure);
    if (this.waiter || this.buffer.length) {
      return Promise.reject(new PythonSessionError('Python protocol received an unsolicited response'));
    }
    return new Promise((resolve, reject) => { this.waiter = { resolve, reject }; });
  }

  private onProtocolData(chunk: Buffer): void {
    if (this.failure) return;
    // Exactly one response is expected per in-flight cell. This prevents a
    // process that floods the pipe with short lines from growing a queue.
    if (!this.waiter || this.buffer.length + chunk.length > MAX_PROTOCOL_BYTES + 1) {
      this.abortProtocol('Python protocol exceeded its limit or sent an unsolicited response');
      return;
    }
    const newline = chunk.indexOf(0x0a);
    if (newline < 0) {
      this.buffer = Buffer.concat([this.buffer, chunk]);
      return;
    }
    if (newline !== chunk.length - 1 || this.buffer.length + newline > MAX_PROTOCOL_BYTES) {
      this.abortProtocol('Python protocol sent multiple responses or exceeded its limit');
      return;
    }
    const line = Buffer.concat([this.buffer, chunk.subarray(0, newline)]);
    this.buffer = Buffer.alloc(0);
    const waiter = this.waiter;
    this.waiter = undefined;
    waiter.resolve(line);
  }

  private abortProtocol(message: string): void {
    this.fail(new PythonSessionError(message));
    this.child.kill('SIGKILL');
  }

  private fail(error: Error): void {
    if (this.failure) return;
    this.failure = error;
    this.waiter?.reject(error);
    this.waiter = undefined;
    this.buffer = Buffer.alloc(0);
  }

  private async withStopClassification(error: unknown): Promise<Error> {
    if (!this.stopObservation) {
      return error instanceof Error ? error : new PythonSessionError(String(error));
    }
    if (error instanceof PythonSessionError && error.stop) return error;
    try {
      const stop = await classifyUnexpectedKernelStop(this.judge, {
        kernel: 'python',
        reasonCode: this.stopObservation.reasonCode,
        ...(this.stopObservation.exitCode === undefined ? {} : { exitCode: this.stopObservation.exitCode }),
        ...(this.stopObservation.signal === undefined ? {} : { signal: this.stopObservation.signal }),
      });
      return new PythonSessionError(
        error instanceof Error ? error.message : String(error),
        { stop },
      );
    } catch {
      // An unavailable optional judge cannot hide the host failure itself.
      return error instanceof Error ? error : new PythonSessionError(String(error));
    }
  }
}

function executionFacts(evidence: ExecutionFacts): ExecutionFacts {
  return {
    schema: evidence.schema,
    outcome: { ...evidence.outcome },
    cleanup: evidence.cleanup,
    phase: evidence.phase,
  };
}

function boundedPositive(value: number | undefined, fallback: number, maximum: number, name: string): number {
  const resolved = value ?? fallback;
  if (!Number.isSafeInteger(resolved) || resolved < 1 || resolved > maximum) {
    throw new PythonSessionError(`${name} must be an integer between 1 and ${maximum}`);
  }
  return resolved;
}

function resolvePythonBin(configured?: string): string {
  const candidates = [configured, process.env['HSM_EXECUTOR_PYTHON_BIN'], '/usr/bin/python3', '/usr/local/bin/python3', '/opt/homebrew/bin/python3'];
  for (const candidate of candidates) {
    if (!candidate || !existsSync(candidate)) continue;
    const canonical = realpathSync(candidate);
    if (statSync(canonical).isFile()) return canonical;
  }
  throw new PythonSessionError('no host-owned Python 3 interpreter is available');
}

function pythonRuntimeRoots(pythonBin: string): string[] {
  const probe = spawnSync(
    pythonBin,
    ['-I', '-S', '-c', 'import json,sys; print(json.dumps(sys.path))'],
    { encoding: 'utf8', timeout: 5_000, env: { PATH: dirname(pythonBin) } },
  );
  if (probe.status !== 0) throw new PythonSessionError('failed to discover Python runtime roots');
  const paths = JSON.parse(probe.stdout.trim()) as unknown;
  if (!Array.isArray(paths)) throw new PythonSessionError('Python runtime roots are invalid');
  return [...new Set(paths
    .filter((path): path is string => typeof path === 'string' && path.startsWith('/') && existsSync(path))
    .map((path) => realpathSync(path))
    .filter((path) => statSync(path).isDirectory()))];
}

function confirmSpawn(child: ChildProcess, linuxConfirmation: boolean): Promise<void> {
  return new Promise((resolve, reject) => {
    let settled = false;
    const finish = (error?: Error) => {
      if (settled) return;
      settled = true;
      if (error) reject(error); else resolve();
    };
    child.once('error', (error) => finish(new PythonSessionError(`Python host spawn failed: ${error.message}`)));
    child.once('close', (code) => finish(new PythonSessionError(`Python host closed during startup (${code})`)));
    if (!linuxConfirmation) {
      child.once('spawn', () => finish());
      return;
    }
    const stream = child.stdio[3];
    if (!stream) {
      finish(new PythonSessionError('Linux Python sandbox attestation pipe is unavailable'));
      return;
    }
    let confirmation = '';
    stream.on('data', (chunk: Buffer) => {
      confirmation += chunk.toString('utf8');
      if (confirmation === 'landlock-seccomp\n') finish();
      else if (!'landlock-seccomp\n'.startsWith(confirmation)) {
        finish(new PythonSessionError('Linux Python sandbox attestation was malformed'));
      }
    });
    stream.on('end', () => finish(new PythonSessionError('Linux Python sandbox ended before attestation')));
  });
}
