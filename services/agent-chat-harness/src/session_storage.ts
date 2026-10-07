/** Provider replay storage lives outside disposable workspaces by default. */
import { existsSync, readdirSync } from 'node:fs';
import { chmod, mkdir, rename, rm, writeFile } from 'node:fs/promises';
import { randomUUID } from 'node:crypto';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';

const override = process.env['HSM_AGENT_CHAT_HARNESS_SESSION_DIR']?.trim();
export const SESSION_DIR = resolve(override || join(homedir(), '.hsmii', 'company-os', 'agent-chat-harness', 'sessions'));
const LEGACY_DIR = resolve('.hsmii/agent-chat-harness-sessions');

export function sessionStorageStatus() {
  let legacyCount = 0;
  let inspectionError: string | undefined;
  if (LEGACY_DIR !== SESSION_DIR && existsSync(LEGACY_DIR)) {
    try {
      legacyCount = readdirSync(LEGACY_DIR, { withFileTypes: true })
        .filter((entry) => entry.isFile() && entry.name.endsWith('.json')).length;
    } catch (error) {
      inspectionError = error instanceof Error ? error.message : String(error);
    }
  }
  return {
    session_dir: SESSION_DIR,
    session_dir_source: override ? 'HSM_AGENT_CHAT_HARNESS_SESSION_DIR' : 'user_home',
    legacy_session_dir: legacyCount || inspectionError ? LEGACY_DIR : null,
    legacy_session_count: legacyCount,
    ...(inspectionError ? { legacy_inspection_error: inspectionError } : {}),
    legacy_recovery: legacyCount || inspectionError
      ? `Preserve ${LEGACY_DIR} before removing this worktree. Stop the harness and copy missing JSON files into ${SESSION_DIR} without overwriting existing files, then verify history through the session endpoint. HSM_AGENT_CHAT_HARNESS_SESSION_DIR can explicitly reopen the old directory. No legacy files are automatically moved or deleted.`
      : null,
  };
}

/** Fail visibly rather than starting over when an old default still owns this session. */
export function assertNoLegacySession(filename: string): void {
  if (!override && LEGACY_DIR !== SESSION_DIR && !existsSync(join(SESSION_DIR, filename)) && existsSync(join(LEGACY_DIR, filename))) {
    throw new Error(`Legacy session remains at ${join(LEGACY_DIR, filename)}. Preserve and copy it to ${join(SESSION_DIR, filename)} without overwriting existing history, or set HSM_AGENT_CHAT_HARNESS_SESSION_DIR explicitly to reopen it. No files were moved or deleted.`);
  }
}

export function warnLegacySessions(): void {
  const status = sessionStorageStatus();
  if (status.legacy_recovery) console.warn(`[agent-chat-harness] ${status.legacy_recovery}`);
}

/** Publish complete private snapshots; interrupted writes leave the previous file intact. */
export async function saveSessionRecord(filename: string, record: unknown): Promise<void> {
  await mkdir(SESSION_DIR, { recursive: true, mode: 0o700 });
  if (!override) await chmod(SESSION_DIR, 0o700);
  const temporary = join(SESSION_DIR, `.pending-${randomUUID()}`);
  try {
    await writeFile(temporary, JSON.stringify(record, null, 2), { encoding: 'utf8', mode: 0o600, flag: 'wx' });
    await rename(temporary, join(SESSION_DIR, filename));
  } finally {
    await rm(temporary, { force: true });
  }
}
