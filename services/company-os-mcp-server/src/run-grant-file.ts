// A governed terminal session renews its run capability grant while the
// provider runs. Children launched with the admission grant in their
// environment read the newest grant from this private file instead.
// Readers: governed-mcp-call.ts, tools/omp-extensions/extensions/
// company-os-run-evidence.ts and .codex/hooks/company_os_governance_hook.py.
import { randomUUID } from "node:crypto";
import { lstatSync, readFileSync } from "node:fs";
import { chmod, lstat, mkdir, rename, writeFile } from "node:fs/promises";
import { dirname, isAbsolute } from "node:path";

export const RUN_GRANT_FILE_SCHEMA = "hsm.company_os.run_grant_file.v1";
const MAX_BYTES = 16 * 1024;

export type RunGrantFile = {
  schema: typeof RUN_GRANT_FILE_SCHEMA;
  company_id: string;
  run_id: string;
  payload: string;
  signature: string;
};

function ownedByThisUser(uid: number): boolean {
  return typeof process.getuid !== "function" || uid === process.getuid();
}

/**
 * The renewed grant for exactly this company and run, or null when no grant
 * file is configured. A configured file that is unsafe, unreadable or names a
 * different run refuses, so a broken renewal never silently widens authority.
 */
export function readRenewedRunGrant(
  path: string | undefined,
  companyId: string,
  runId: string,
): { payload: string; signature: string } | null {
  const filePath = path?.trim();
  if (!filePath) return null;
  if (!isAbsolute(filePath)) throw new Error("run grant file path must be absolute");
  const stat = lstatSync(filePath);
  if (!stat.isFile() || stat.isSymbolicLink() || (stat.mode & 0o077) !== 0
      || !ownedByThisUser(stat.uid) || stat.size > MAX_BYTES) {
    throw new Error("run grant file must be a private regular file owned by this user");
  }
  let value: unknown;
  try {
    value = JSON.parse(readFileSync(filePath, "utf8"));
  } catch {
    throw new Error("run grant file is not valid JSON");
  }
  const grant = value as Partial<RunGrantFile> | null;
  if (!grant || grant.schema !== RUN_GRANT_FILE_SCHEMA
      || grant.company_id !== companyId || grant.run_id !== runId
      || typeof grant.payload !== "string" || !grant.payload
      || typeof grant.signature !== "string" || !grant.signature) {
    throw new Error("run grant file does not match this company and run");
  }
  return { payload: grant.payload, signature: grant.signature };
}

/** Atomically replace the grant file; its directory must already be private. */
export async function writeRunGrantFile(path: string, grant: Omit<RunGrantFile, "schema">): Promise<void> {
  if (!isAbsolute(path)) throw new Error("run grant file path must be absolute");
  const directory = dirname(path);
  await mkdir(directory, { recursive: true, mode: 0o700 });
  const directoryStat = await lstat(directory);
  if (!directoryStat.isDirectory() || directoryStat.isSymbolicLink()
      || !ownedByThisUser(directoryStat.uid)) {
    throw new Error("run grant directory must be a directory owned by this user");
  }
  await chmod(directory, 0o700);
  const temporary = `${path}.${randomUUID()}.tmp`;
  const body: RunGrantFile = { schema: RUN_GRANT_FILE_SCHEMA, ...grant };
  await writeFile(temporary, JSON.stringify(body), { mode: 0o600, flag: "wx" });
  await rename(temporary, path);
}
