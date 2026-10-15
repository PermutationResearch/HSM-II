import { spawn, type ChildProcess, type SpawnOptions } from 'node:child_process';
import {
  resolveKernelSandbox,
  type KernelSandboxRequest,
  type KernelSandboxDecision,
  type SandboxAttestation,
} from './kernel-sandbox.js';

/** Availability is a dispatch hint, never evidence that a policy was installed. */
export function sandboxCapabilities(platform: NodeJS.Platform = process.platform): {
  platform: NodeJS.Platform;
  backend: SandboxAttestation['mechanism'] | null;
  available: boolean;
  reason?: string;
} {
  if (platform === 'darwin') return { platform, backend: 'seatbelt', available: true };
  if (platform === 'linux') return { platform, backend: 'landlock-seccomp', available: true };
  return {
    platform,
    backend: null,
    available: false,
    reason: platform === 'win32'
      ? 'Windows containment has not been validated; no production sandbox backend is available'
      : `No production sandbox backend is available for ${platform}`,
  };
}

export interface SandboxLaunchRequest extends Omit<KernelSandboxRequest, 'nodeBin' | 'workerArgs' | 'attestationFd' | 'unsandboxedOptOut'> {
  executable: string;
  argv: string[];
}

/** Every shared-interface launch requires confinement, including development. */
export function prepareSandboxLaunch(request: SandboxLaunchRequest): KernelSandboxDecision {
  const capabilities = sandboxCapabilities(request.platform);
  if (!capabilities.available) throw new Error(`refusing sandbox launch: ${capabilities.reason}`);
  const { executable, argv, ...policy } = request;
  return resolveKernelSandbox({
    ...policy,
    nodeBin: executable,
    workerArgs: argv,
    unsandboxedOptOut: false,
    attestationFd: capabilities.platform === 'linux' ? 3 : undefined,
  });
}

export class SandboxStartupError extends Error {
  constructor(
    readonly reason: 'spawn-failed' | 'closed-before-confirmation' | 'confirmation-ended' | 'confirmation-unavailable' | 'malformed-confirmation' | 'confirmation-timeout',
    message: string,
  ) { super(message); }
}

export interface SandboxExit {
  code: number | null;
  signal: NodeJS.Signals | null;
}

/** Owns one native launch and the host-owned confirmation pipe at fd 3.
 * Callers own protocol/output consumption; close proves direct child + stdio
 * closure only. It does not independently prove every descendant was reaped.
 */
export class SandboxProcess {
  readonly child: ChildProcess;
  readonly closed: Promise<SandboxExit>;
  private readonly readiness: Promise<SandboxAttestation>;
  private confirmed?: SandboxAttestation;
  private ended = false;
  private termination?: Promise<boolean>;

  constructor(decision: KernelSandboxDecision, options: SpawnOptions, startupTimeoutMs = 5_000) {
    if (!decision.attestation.enforced || decision.attestation.mechanism === 'none') {
      throw new Error('refusing sandbox launch without mandatory kernel enforcement');
    }
    const linux = decision.attestation.mechanism === 'landlock-seccomp';
    const stdio = options.stdio;
    if (!Array.isArray(stdio) || stdio.length < 3 || (linux && stdio[3] !== 'pipe')) {
      throw new Error('sandbox launch requires explicit stdio ownership and a Linux confirmation pipe at fd 3');
    }
    this.child = spawn(decision.command, decision.args, { ...options, detached: false });
    this.closed = new Promise((resolve) => {
      this.child.once('close', (code, signal) => {
        this.ended = true;
        resolve({ code, signal });
      });
    });
    this.readiness = new Promise((resolve, reject) => {
      let settled = false;
      const startupTimer = setTimeout(() => finish(new SandboxStartupError('confirmation-timeout', 'sandbox enforcement confirmation timed out')), startupTimeoutMs);
      const finish = (error?: Error) => {
        if (settled) return;
        settled = true;
        clearTimeout(startupTimer);
        if (error) reject(error);
        else {
          this.confirmed = decision.attestation;
          resolve(decision.attestation);
        }
      };
      this.child.once('error', (error) => finish(new SandboxStartupError('spawn-failed', `sandbox spawn failed: ${error.message}`)));
      this.child.once('close', () => finish(new SandboxStartupError('closed-before-confirmation', 'sandbox closed before enforcement confirmation')));
      if (!linux) {
        this.child.once('spawn', () => finish());
        return;
      }
      const stream = this.child.stdio[3];
      if (!stream) {
        finish(new SandboxStartupError('confirmation-unavailable', 'Linux sandbox confirmation pipe is unavailable'));
        return;
      }
      let confirmation = '';
      stream.on('data', (chunk: Buffer) => {
        if (settled) return;
        confirmation += chunk.toString('utf8');
        const expected = 'landlock-seccomp\n';
        if (!expected.startsWith(confirmation)) finish(new SandboxStartupError('malformed-confirmation', 'Linux sandbox attestation was malformed'));
        else if (confirmation === expected) finish();
      });
      stream.once('end', () => finish(new SandboxStartupError('confirmation-ended', 'Linux sandbox ended before attestation confirmation')));
    });
    // Consumers may observe close instead of awaiting readiness. Always retain
    // a rejection handler and stop a launch whose boundary was not confirmed.
    void this.readiness.catch(() => { void this.terminate(); });
  }

  ready(): Promise<SandboxAttestation> { return this.readiness; }

  /** Missing evidence is explicit until the host observes confirmation. */
  get sandboxAttestation(): SandboxAttestation | undefined { return this.confirmed; }

  async terminate(timeoutMs = 2_000): Promise<boolean> {
    if (this.ended) return true;
    if (this.termination) return this.termination;
    const attempt = this.killAndConfirm(timeoutMs);
    this.termination = attempt;
    const confirmed = await attempt;
    if (!confirmed && this.termination === attempt) this.termination = undefined;
    return confirmed;
  }

  private async killAndConfirm(timeoutMs: number): Promise<boolean> {
    try {
      if (!this.child.kill('SIGKILL') && !this.ended) return false;
    } catch { return false; }
    if (this.ended) return true;
    let timer: NodeJS.Timeout | undefined;
    const deadline = new Promise<false>((resolve) => {
      timer = setTimeout(() => resolve(false), timeoutMs);
    });
    try { return await Promise.race([this.closed.then(() => true), deadline]); }
    finally { if (timer) clearTimeout(timer); }
  }
}
