// Sandboxed code-mode host (bead hsm-nanocodex-governed-code-mode-b5l,
// executor host arc). Spawns `code-mode-runtime.mjs` under the executor's
// hardening lane and exposes the NDJSON wire protocol the Rust
// `CodeModeDriver` speaks (execute/tool_result in, tool_call/notify/yielded/
// done/error out, 8 MiB line cap).
//
// Hardening: same lane as `runSubprocess` (Node `--permission --no-addons`,
// fs-read scoped only to the runtime file, with a mandatory zero-network
// kernel layer) with ONE deliberate,
// necessary difference: `--disallow-code-generation-from-strings` is OMITTED,
// because evaluating model-authored cell source via `new AsyncFunction(...)`
// IS the code-mode feature. In exchange the host gains a guarantee upstream's
// raw-node host never had: under `--permission` it has NO network access and
// NO child-process spawn at all — nested tool effects only ever travel over
// stdio to the governed driver.
//
// Packaging note: the runtime ships as an .mjs asset next to this module; the
// tsc dist build must copy it (tests run from src via tsx, where it resolves
// directly).

import { spawn, type ChildProcess } from 'node:child_process';
import { realpathSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import {
  resolveKernelSandbox,
  type KernelSandboxDecision,
} from './kernel-sandbox.js';

/** Protocol line-content cap, matching the Rust core's MAX_PROTOCOL_LINE_BYTES. */
export const MAX_PROTOCOL_LINE_BYTES = 8 * 1024 * 1024;
export const MAX_PENDING_PROTOCOL_FRAMES = 1024;
export const MAX_PENDING_PROTOCOL_BYTES = 16 * 1024 * 1024;
export const MAX_CODE_MODE_SESSION_MS = 10 * 60 * 1000;
export const CODE_MODE_TERMINATION_TIMEOUT_MS = 2_000;

export interface CodeModeHostOptions {
  nodeBin?: string;
  workspaceRoot: string;
  platform?: NodeJS.Platform;
  /** Test seam; production always uses the exported hard limit. */
  maxSessionMs?: number;
  /** Test seams for proving queued-frame limits without producing 1,000 frames. */
  maxPendingFrames?: number;
  maxPendingBytes?: number;
  /** Test seam; production waits up to the exported teardown bound. */
  terminationTimeoutMs?: number;
}

export class CodeModeHostError extends Error {}

/** One spawned, sandboxed code-mode host child. */
export class CodeModeHost {
  private readonly child: ChildProcess;
  private confirmedSandboxAttestation: KernelSandboxDecision['attestation'] | undefined;
  private readonly readiness: Promise<KernelSandboxDecision['attestation']>;
  private resolveReadiness!: (attestation: KernelSandboxDecision['attestation']) => void;
  private rejectReadiness!: (error: Error) => void;
  private readinessSettled = false;
  private buffer: Buffer = Buffer.alloc(0);
  private readonly pendingLines: Buffer[] = [];
  private pendingBytes = 0;
  private readonly waiters: Array<{
    resolve: (line: Buffer | null) => void;
    reject: (error: Error) => void;
  }> = [];
  private readonly failureWaiters: Array<(error: Error) => void> = [];
  private failure: Error | null = null;
  private ended = false;
  private readonly leaseTimer: NodeJS.Timeout;
  private readonly maxPendingFrames: number;
  private readonly maxPendingBytes: number;
  private readonly terminationTimeoutMs: number;
  private readonly closed: Promise<void>;
  private resolveClosed!: () => void;
  private termination: Promise<boolean> | null = null;

  constructor(options: CodeModeHostOptions) {
    const nodeBin = options.nodeBin ?? process.execPath;
    this.maxPendingFrames = options.maxPendingFrames ?? MAX_PENDING_PROTOCOL_FRAMES;
    this.maxPendingBytes = options.maxPendingBytes ?? MAX_PENDING_PROTOCOL_BYTES;
    this.terminationTimeoutMs =
      options.terminationTimeoutMs ?? CODE_MODE_TERMINATION_TIMEOUT_MS;
    this.closed = new Promise<void>((resolve) => {
      this.resolveClosed = resolve;
    });
    this.readiness = new Promise((resolve, reject) => {
      this.resolveReadiness = resolve;
      this.rejectReadiness = reject;
    });
    // A direct CodeModeHost consumer may only use the protocol and never call
    // ready(); retain a rejection handler while preserving the original
    // promise for the session registry's fail-closed await.
    void this.readiness.catch(() => {});
    const runtimeFile = realpathSync(
      fileURLToPath(new URL('./code-mode-runtime.mjs', import.meta.url)),
    );
    const workspaceRoot = realpathSync(options.workspaceRoot);
    const workerArgs = [
      '--permission',
      '--no-addons',
      '--max-old-space-size=256',
      // NOTE: no --disallow-code-generation-from-strings — see module header.
      `--allow-fs-read=${runtimeFile}`,
      runtimeFile,
    ];
    // Code mode executes model-authored JavaScript, so its kernel boundary is
    // mandatory even while the older /execute lane remains promotion-gated.
    // In particular, the general development opt-out must never weaken this
    // path: an unsupported platform fails session creation closed.
    const decision = resolveKernelSandbox({
      nodeBin,
      workerArgs,
      workspaceRoot,
      entryFile: runtimeFile,
      profile: 'code-mode',
      platform: options.platform,
      unsandboxedOptOut: false,
      attestationFd: (options.platform ?? process.platform) === 'linux' ? 3 : undefined,
    });
    const command = decision.command;
    const args = decision.args;
    const linuxConfirmation = decision.attestation.mechanism === 'landlock-seccomp';
    this.child = spawn(command, args, {
      cwd: workspaceRoot,
      // Never pass request-controlled loader/launcher environment. Code-mode
      // cells receive capabilities through the protocol, not ambient env.
      env: { PATH: process.env.PATH ?? '' },
      stdio: linuxConfirmation
        ? ['pipe', 'pipe', 'pipe', 'pipe']
        : ['pipe', 'pipe', 'pipe'],
    });
    this.child.on('spawn', () => {
      if (!linuxConfirmation) this.confirmReady(decision.attestation);
    });
    if (linuxConfirmation) {
      let confirmation = '';
      const confirmationStream = this.child.stdio[3];
      if (!confirmationStream) {
        this.fail(new CodeModeHostError('Linux sandbox attestation pipe is unavailable'));
        void this.terminate();
      } else {
        confirmationStream.on('data', (chunk: Buffer) => {
          if (this.readinessSettled) return;
          confirmation += chunk.toString('utf8');
          const expected = 'landlock-seccomp\n';
          if (!expected.startsWith(confirmation)) {
            this.fail(new CodeModeHostError('Linux sandbox attestation was malformed'));
            void this.terminate();
          } else if (confirmation === expected) {
            this.confirmReady(decision.attestation);
          }
        });
        confirmationStream.on('end', () => {
          if (!this.readinessSettled) {
            this.fail(new CodeModeHostError('Linux sandbox ended before attestation confirmation'));
          }
        });
      }
    }
    this.child.stdout?.on('data', (chunk: Buffer) => this.onData(chunk));
    // Always drain stderr. Model console output is intentionally not part of
    // the protocol, and an unread pipe would let a noisy cell deadlock itself.
    this.child.stderr?.on('data', () => {});
    this.child.on('error', (error) => this.fail(new CodeModeHostError(`host spawn failed: ${error.message}`)));
    this.child.on('close', () => this.onClose());
    this.leaseTimer = setTimeout(() => {
      this.fail(new CodeModeHostError('code-mode host exceeded its absolute session lease'));
      void this.terminate();
    }, options.maxSessionMs ?? MAX_CODE_MODE_SESSION_MS);
    this.leaseTimer.unref();
  }

  /** Resolves only after the platform boundary is observable at runtime. */
  ready(): Promise<KernelSandboxDecision['attestation']> {
    return this.readiness;
  }

  get sandboxAttestation(): KernelSandboxDecision['attestation'] {
    if (!this.confirmedSandboxAttestation) {
      throw new CodeModeHostError('sandbox attestation is not confirmed');
    }
    return this.confirmedSandboxAttestation;
  }

  /** Sends one protocol message as an NDJSON line. */
  sendLine(message: unknown): void {
    if (this.failure) throw this.failure;
    const encoded = `${JSON.stringify(message)}\n`;
    this.child.stdin?.write(encoded);
  }

  /**
   * Receives the next protocol line's content (newline stripped), or null at
   * end of stream. Rejects when a line exceeds the 8 MiB cap; the host is
   * killed, matching the Rust decoder's sticky poison.
   */
  nextLine(): Promise<Buffer | null> {
    if (this.pendingLines.length > 0) {
      const line = this.pendingLines.shift() ?? null;
      if (line) this.pendingBytes = Math.max(0, this.pendingBytes - line.length);
      return Promise.resolve(line);
    }
    if (this.failure) return Promise.reject(this.failure);
    if (this.ended) return Promise.resolve(null);
    return new Promise((resolve, reject) => {
      this.waiters.push({ resolve, reject });
    });
  }

  /** Resolves when the host enters its sticky failed state. Test/monitor seam. */
  failureSignal(): Promise<Error> {
    if (this.failure) return Promise.resolve(this.failure);
    return new Promise((resolve) => this.failureWaiters.push(resolve));
  }

  /**
   * Hard-terminates the host and confirms its `close` event before success.
   * Signal delivery alone is not teardown evidence; a timed-out close remains
   * unconfirmed so the owning registry can retain reconciliation state.
   */
  async terminate(): Promise<boolean> {
    clearTimeout(this.leaseTimer);
    if (this.ended) return true;
    if (this.termination) return this.termination;
    const termination = this.killAndConfirmClose();
    this.termination = termination;
    const result = await termination;
    if (!result && this.termination === termination) this.termination = null;
    return result;
  }

  private async killAndConfirmClose(): Promise<boolean> {
    if (!this.child.kill('SIGKILL') && !this.ended) return false;
    if (this.ended) return true;
    let timer: NodeJS.Timeout | undefined;
    const timedOut = new Promise<false>((resolve) => {
      timer = setTimeout(() => resolve(false), this.terminationTimeoutMs);
      timer.unref();
    });
    const confirmed = this.closed.then(() => true as const);
    const result = await Promise.race([confirmed, timedOut]);
    if (timer) clearTimeout(timer);
    return result;
  }

  private onData(chunk: Buffer): void {
    if (this.failure) return;
    this.buffer = Buffer.concat([this.buffer, chunk]);
    for (;;) {
      const newline = this.buffer.indexOf(0x0a);
      if (newline < 0) {
        if (this.buffer.length >= MAX_PROTOCOL_LINE_BYTES) {
          this.fail(new CodeModeHostError('code-mode protocol line exceeded 8 MiB'));
          void this.terminate();
        }
        return;
      }
      if (newline >= MAX_PROTOCOL_LINE_BYTES) {
        this.fail(new CodeModeHostError('code-mode protocol line exceeded 8 MiB'));
        void this.terminate();
        return;
      }
      const line = this.buffer.subarray(0, newline);
      this.buffer = this.buffer.subarray(newline + 1);
      const waiter = this.waiters.shift();
      if (waiter) waiter.resolve(Buffer.from(line));
      else {
        if (
          this.pendingLines.length >= this.maxPendingFrames ||
          this.pendingBytes + line.length > this.maxPendingBytes
        ) {
          this.fail(new CodeModeHostError('code-mode host exceeded its pending protocol quota'));
          void this.terminate();
          return;
        }
        const retained = Buffer.from(line);
        this.pendingLines.push(retained);
        this.pendingBytes += retained.length;
      }
    }
  }

  private onClose(): void {
    clearTimeout(this.leaseTimer);
    this.ended = true;
    this.resolveClosed();
    if (!this.readinessSettled) {
      this.fail(new CodeModeHostError('code-mode host closed before sandbox confirmation'));
    }
    // Leftover bytes without a newline mirror the Rust decoder's
    // ended-mid-line failure; a clean end resolves null (EOF).
    if (!this.failure && this.buffer.length > 0) {
      this.fail(new CodeModeHostError('code-mode host ended mid-line'));
      return;
    }
    for (const waiter of this.waiters.splice(0)) waiter.resolve(null);
  }

  private fail(error: Error): void {
    if (this.failure) return;
    this.failure = error;
    if (!this.readinessSettled) {
      this.readinessSettled = true;
      this.rejectReadiness(error);
    }
    for (const waiter of this.waiters.splice(0)) waiter.reject(error);
    for (const resolve of this.failureWaiters.splice(0)) resolve(error);
  }

  private confirmReady(attestation: KernelSandboxDecision['attestation']): void {
    if (this.readinessSettled) return;
    this.readinessSettled = true;
    this.confirmedSandboxAttestation = attestation;
    this.resolveReadiness(attestation);
  }
}
