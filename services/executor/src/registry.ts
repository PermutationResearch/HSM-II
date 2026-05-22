/**
 * Per-workspace sidecar registry.
 *
 * Persists running executor sidecar info to ~/.hsm/executor-sidecars.json.
 * Allows same-cwd processes to reuse an already-running executor instead of
 * starting a new one.  PI-executor-style lifecycle management.
 */

import { readFile, writeFile, mkdir } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { homedir } from 'node:os';
import type { SidecarRecord, SidecarRegistry } from './types.js';

const REGISTRY_VERSION = 1;
const REGISTRY_PATH = join(homedir(), '.hsm', 'executor-sidecars.json');

async function readRegistry(): Promise<SidecarRegistry> {
  try {
    const raw = await readFile(REGISTRY_PATH, 'utf8');
    const parsed = JSON.parse(raw) as SidecarRegistry;
    return { version: REGISTRY_VERSION, sidecars: parsed.sidecars ?? {} };
  } catch {
    return { version: REGISTRY_VERSION, sidecars: {} };
  }
}

async function writeRegistry(registry: SidecarRegistry): Promise<void> {
  await mkdir(join(homedir(), '.hsm'), { recursive: true });
  await writeFile(REGISTRY_PATH, JSON.stringify(registry, null, 2), 'utf8');
}

function normalizeCwd(cwd: string): string {
  return resolve(cwd);
}

/** Register that this process is the sidecar for the given working directory. */
export async function registerSidecar(record: SidecarRecord): Promise<void> {
  const reg = await readRegistry();
  reg.sidecars[normalizeCwd(record.cwd)] = { ...record, cwd: normalizeCwd(record.cwd) };
  await writeRegistry(reg);
}

/** Remove the sidecar registration for the given cwd. */
export async function unregisterSidecar(cwd: string, pid?: number): Promise<void> {
  const reg = await readRegistry();
  const key = normalizeCwd(cwd);
  const existing = reg.sidecars[key];
  if (!existing) return;
  if (pid !== undefined && existing.pid !== pid) return;
  delete reg.sidecars[key];
  await writeRegistry(reg);
}

/** Get the registered sidecar for a working directory (if any). */
export async function getRegisteredSidecar(cwd: string): Promise<SidecarRecord | undefined> {
  const reg = await readRegistry();
  return reg.sidecars[normalizeCwd(cwd)];
}

/** Check if the registered sidecar is still alive (process exists + health endpoint responds). */
export async function isSidecarAlive(record: SidecarRecord): Promise<boolean> {
  // Check process is still running
  try {
    process.kill(record.pid, 0);
  } catch {
    return false;
  }

  // Check HTTP health endpoint
  try {
    const res = await fetch(`${record.baseUrl}/health`, {
      signal: AbortSignal.timeout(2_000),
    });
    return res.ok;
  } catch {
    return false;
  }
}

/**
 * Find a healthy running sidecar for the given working directory.
 * Returns undefined if none is registered or the registered one is dead.
 */
export async function findRunningSidecar(cwd: string): Promise<SidecarRecord | undefined> {
  const record = await getRegisteredSidecar(cwd);
  if (!record) return undefined;

  const alive = await isSidecarAlive(record);
  if (!alive) {
    // Clean up stale record
    await unregisterSidecar(cwd, record.pid);
    return undefined;
  }

  return record;
}

/** List all registered sidecars. */
export async function listSidecars(): Promise<SidecarRecord[]> {
  const reg = await readRegistry();
  return Object.values(reg.sidecars);
}
