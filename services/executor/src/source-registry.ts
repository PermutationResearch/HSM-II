import { timingSafeEqual } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import type { ToolSource } from './types.js';

export interface PublicToolSource {
  name: string;
  type: ToolSource['type'];
  description?: string;
  enabled: boolean;
}

interface ScopedSources {
  expiresAtMs: number;
  sources: Map<string, ToolSource>;
}

interface SourceRegistryOptions {
  ttlMs?: number;
  now?: () => number;
}

export const DEFAULT_EXECUTION_SOURCE_TTL_MS = 65 * 60 * 1000;
const EXECUTION_ID_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;
export const EXECUTION_SCOPED_SOURCE_NAMES = new Set(['company_os']);

function sourceAdminToken(env: NodeJS.ProcessEnv): string | undefined {
  const value = env['HSM_EXECUTOR_SOURCE_ADMIN_TOKEN']?.trim();
  return value || undefined;
}

export function executionSourceMutationAuthorized(
  authorization: string | undefined,
  env: NodeJS.ProcessEnv = process.env,
): boolean {
  const expected = sourceAdminToken(env);
  if (!expected || !authorization?.startsWith('Bearer ')) return false;
  const supplied = authorization.slice('Bearer '.length);
  const expectedBytes = Buffer.from(expected);
  const suppliedBytes = Buffer.from(supplied);
  return (
    expectedBytes.length === suppliedBytes.length &&
    timingSafeEqual(expectedBytes, suppliedBytes)
  );
}

export class ExecutionSourceRegistry {
  private readonly overlays = new Map<string, ScopedSources>();
  private readonly ttlMs: number;
  private readonly now: () => number;

  constructor(options: SourceRegistryOptions = {}) {
    this.ttlMs = options.ttlMs ?? DEFAULT_EXECUTION_SOURCE_TTL_MS;
    this.now = options.now ?? Date.now;
  }

  register(executionId: string, source: ToolSource): void {
    this.requireExecutionId(executionId);
    if (!EXECUTION_SCOPED_SOURCE_NAMES.has(source.name)) {
      throw new Error('source is not execution-scoped');
    }
    this.sweep();
    const entry = this.overlays.get(executionId) ?? {
      expiresAtMs: this.now() + this.ttlMs,
      sources: new Map<string, ToolSource>(),
    };
    const existing = entry.sources.get(source.name);
    if (existing && !isDeepStrictEqual(existing, source)) {
      throw new Error('execution source already registered with different configuration');
    }
    entry.expiresAtMs = this.now() + this.ttlMs;
    if (!existing) entry.sources.set(source.name, structuredClone(source));
    this.overlays.set(executionId, entry);
  }

  list(executionId: string | undefined, baseSources: ToolSource[]): ToolSource[] {
    this.sweep();
    const scopedEntry = executionId ? this.overlays.get(executionId) : undefined;
    const scopedNames = scopedEntry
      ? new Set(scopedEntry.sources.keys())
      : new Set<string>();
    const base = baseSources.filter(
      (source) =>
        !scopedNames.has(source.name) &&
        !(executionId && EXECUTION_SCOPED_SOURCE_NAMES.has(source.name)),
    );
    const scoped = scopedEntry ? Array.from(scopedEntry.sources.values()) : [];
    return [...scoped, ...base].map((source) => structuredClone(source));
  }

  resolve(
    executionId: string | undefined,
    baseSources: ToolSource[],
    sourceName: string,
  ): ToolSource | undefined {
    return this.list(executionId, baseSources).find((source) => source.name === sourceName);
  }

  listPublic(executionId: string | undefined, baseSources: ToolSource[]): PublicToolSource[] {
    return this.list(executionId, baseSources).map((source) => ({
      name: source.name,
      type: source.type,
      ...(source.description ? { description: source.description } : {}),
      enabled: source.enabled !== false,
    }));
  }

  remove(executionId: string): void {
    this.overlays.delete(executionId);
  }

  touch(executionId: string): boolean {
    this.requireExecutionId(executionId);
    this.sweep();
    const entry = this.overlays.get(executionId);
    if (!entry) return false;
    entry.expiresAtMs = this.now() + this.ttlMs;
    return true;
  }

  sweepExpired(): void {
    this.sweep();
  }

  private sweep(): void {
    const now = this.now();
    for (const [executionId, entry] of this.overlays) {
      if (entry.expiresAtMs <= now) this.overlays.delete(executionId);
    }
  }

  private requireExecutionId(executionId: string): void {
    if (!EXECUTION_ID_PATTERN.test(executionId)) {
      throw new Error('invalid executionId');
    }
  }
}

export const executionSourceRegistry = new ExecutionSourceRegistry();
