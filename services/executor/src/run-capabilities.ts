import { createHash } from 'node:crypto';
import { realpathSync, statSync } from 'node:fs';
import type { ExecuteRequest } from './types.js';

const MAX_RUN_CAPABILITIES = 1_024;
const MAX_TTL_MS = 65 * 60 * 1_000;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export interface RunCapability {
  companyId: string;
  runId: string;
  workspaceRoot: string;
  expiresAtMs: number;
}

/** The run bearer grants one bounded execution shape; request fields cannot widen it. */
export function runScopedExecuteRequest(
  request: unknown,
  capability: RunCapability,
): ExecuteRequest {
  if (typeof request !== 'object' || request === null || Array.isArray(request) ||
      typeof (request as Record<string, unknown>).code !== 'string' ||
      Object.keys(request).some((key) => key !== 'code')) {
    throw new Error('run execution accepts code only');
  }
  return {
    code: (request as { code: string }).code,
    cwd: capability.workspaceRoot,
    timeout: 30_000,
    allowInteraction: false,
  };
}

export class RunCapabilityRegistry {
  private readonly entries = new Map<string, RunCapability>();

  constructor(private readonly now: () => number = Date.now) {}

  register(input: {
    token: string;
    companyId: string;
    runId: string;
    workspaceRoot: string;
    ttlMs?: number;
  }): void {
    this.sweep();
    if (this.entries.size >= MAX_RUN_CAPABILITIES) throw new Error('run capability limit reached');
    if (!/^[0-9a-f]{64}$/i.test(input.token)) throw new Error('run token must be 256-bit hex');
    if (!UUID.test(input.companyId) || !UUID.test(input.runId)) throw new Error('run identity is invalid');
    if (!Number.isSafeInteger(input.ttlMs ?? MAX_TTL_MS) ||
        (input.ttlMs ?? MAX_TTL_MS) < 1 || (input.ttlMs ?? MAX_TTL_MS) > MAX_TTL_MS) {
      throw new Error('run capability lifetime is invalid');
    }
    const root = realpathSync(input.workspaceRoot);
    if (root === '/' || !statSync(root).isDirectory()) throw new Error('run workspace root is invalid');
    const digest = createHash('sha256').update(input.token).digest('hex');
    if (this.entries.has(digest)) throw new Error('run token is already registered');
    this.entries.set(digest, {
      companyId: input.companyId,
      runId: input.runId,
      workspaceRoot: root,
      expiresAtMs: this.now() + (input.ttlMs ?? MAX_TTL_MS),
    });
  }

  authorize(authorization: string | undefined): RunCapability | undefined {
    this.sweep();
    if (!authorization?.startsWith('Bearer ')) return undefined;
    const token = authorization.slice('Bearer '.length);
    if (!/^[0-9a-f]{64}$/i.test(token)) return undefined;
    const digest = createHash('sha256').update(token).digest('hex');
    return this.entries.get(digest);
  }

  revoke(token: string): void {
    this.entries.delete(createHash('sha256').update(token).digest('hex'));
  }

  private sweep(): void {
    const now = this.now();
    for (const [digest, entry] of this.entries) {
      if (entry.expiresAtMs <= now) this.entries.delete(digest);
    }
  }
}

export const runCapabilities = new RunCapabilityRegistry();
