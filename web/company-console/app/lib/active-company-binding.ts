import { randomUUID } from "node:crypto";
import { chmod, lstat, mkdir, readFile, rename, unlink, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { isRecordValue } from "@/app/lib/json-value";

const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const ACTIVE_SCHEMA = "hsm.company_os.active_company.v1";
const ACTIVE_FILE = "company-os-active-company.env";
const TENANT_DIRECTORY = "company-os-tenants";

type Environment = Record<string, string | undefined>;

export type ActiveCompanyBinding = {
  companyId: string;
  principalToken: string;
};

function normalizedCompanyId(value: string): string {
  const companyId = value.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) throw new Error("active Company OS company_id is invalid");
  return companyId;
}

function validatedPrincipalToken(value: string): string {
  const token = value.trim();
  if (!token || token.length > 512 || /[\r\n\0]/.test(token)) {
    throw new Error("active Company OS principal credential is invalid");
  }
  return token;
}

export function companyOsAuthHome(env: Environment = process.env): string {
  return resolve(
    env.HSM_COMPANY_OS_AUTH_HOME
      ?? join(homedir(), ".hsmii"),
  );
}

function activeFile(authHome: string): string {
  return join(authHome, ACTIVE_FILE);
}

function tenantFile(authHome: string, companyId: string): string {
  return join(authHome, TENANT_DIRECTORY, `${normalizedCompanyId(companyId)}.env`);
}

async function assertPrivatePath(path: string, kind: "file" | "directory"): Promise<void> {
  const stat = await lstat(path);
  const validType = kind === "file" ? stat.isFile() : stat.isDirectory();
  if (!validType || stat.isSymbolicLink()) {
    throw new Error(`Company OS ${kind} must be a non-symlink ${kind}: ${path}`);
  }
  if ((stat.mode & 0o077) !== 0) {
    throw new Error(`Company OS ${kind} must not be accessible by group or other users: ${path}`);
  }
  const currentUid = process.getuid?.();
  if (currentUid !== undefined && stat.uid !== currentUid) {
    throw new Error(`Company OS ${kind} must be owned by the current user: ${path}`);
  }
}

async function ensurePrivateDirectory(path: string): Promise<void> {
  await mkdir(path, { recursive: true, mode: 0o700 });
  const stat = await lstat(path);
  if (!stat.isDirectory() || stat.isSymbolicLink()) {
    throw new Error(`Company OS auth directory must be a non-symlink directory: ${path}`);
  }
  const currentUid = process.getuid?.();
  if (currentUid !== undefined && stat.uid !== currentUid) {
    throw new Error(`Company OS auth directory must be owned by the current user: ${path}`);
  }
  await chmod(path, 0o700);
  await assertPrivatePath(path, "directory");
}

async function readPrivateFile(path: string): Promise<string | null> {
  try {
    await assertPrivatePath(path, "file");
    return await readFile(path, "utf8");
  } catch (error) {
    if (isRecordValue(error) && error.code === "ENOENT") return null;
    throw error;
  }
}

async function writePrivateFile(path: string, contents: string): Promise<void> {
  await ensurePrivateDirectory(resolve(path, ".."));
  try {
    await assertPrivatePath(path, "file");
  } catch (error) {
    if (!isRecordValue(error) || error.code !== "ENOENT") throw error;
  }
  const temporary = `${path}.tmp.${process.pid}.${randomUUID()}`;
  await writeFile(temporary, contents, { encoding: "utf8", flag: "wx", mode: 0o600 });
  await chmod(temporary, 0o600);
  await rename(temporary, path);
}

function parseEnvironmentFile(raw: string): Map<string, string> {
  const values = new Map<string, string>();
  for (const sourceLine of raw.split(/\r?\n/)) {
    const line = sourceLine.trim();
    if (!line || line.startsWith("#")) continue;
    const separator = line.indexOf("=");
    if (separator <= 0) continue;
    const key = line.slice(0, separator).trim();
    const value = line.slice(separator + 1).trim();
    values.set(key, value);
  }
  return values;
}

export async function readStoredCompanyBinding(
  requestedCompanyId: string,
  env: Environment = process.env,
): Promise<ActiveCompanyBinding | null> {
  const companyId = normalizedCompanyId(requestedCompanyId);
  const raw = await readPrivateFile(tenantFile(companyOsAuthHome(env), companyId));
  if (raw === null) return null;
  const values = parseEnvironmentFile(raw);
  const boundCompanyId = normalizedCompanyId(values.get("HSM_COMPANY_ID") ?? "");
  if (boundCompanyId !== companyId) {
    throw new Error("stored Company OS principal binding contradicts its tenant path");
  }
  return {
    companyId,
    principalToken: validatedPrincipalToken(values.get("HSM_PRINCIPAL_TOKEN") ?? ""),
  };
}

export async function persistActiveCompanyBinding(
  binding: ActiveCompanyBinding,
  env: Environment = process.env,
): Promise<void> {
  const companyId = normalizedCompanyId(binding.companyId);
  const principalToken = validatedPrincipalToken(binding.principalToken);
  const authHome = companyOsAuthHome(env);
  await ensurePrivateDirectory(authHome);
  await writePrivateFile(
    tenantFile(authHome, companyId),
    `HSM_COMPANY_ID=${companyId}\nHSM_PRINCIPAL_TOKEN=${principalToken}\n`,
  );
  await writePrivateFile(
    activeFile(authHome),
    `HSM_ACTIVE_COMPANY_SCHEMA=${ACTIVE_SCHEMA}\nHSM_COMPANY_ID=${companyId}\n`,
  );
}

export async function readActiveCompanyId(env: Environment = process.env): Promise<string | null> {
  const raw = await readPrivateFile(activeFile(companyOsAuthHome(env)));
  if (raw === null) return null;
  const values = parseEnvironmentFile(raw);
  if (values.get("HSM_ACTIVE_COMPANY_SCHEMA") !== ACTIVE_SCHEMA) {
    throw new Error("active Company OS selection has an unsupported schema");
  }
  return normalizedCompanyId(values.get("HSM_COMPANY_ID") ?? "");
}

export async function clearActiveCompanySelection(
  expectedCompanyId: string | null,
  env: Environment = process.env,
): Promise<void> {
  const path = activeFile(companyOsAuthHome(env));
  const activeCompanyId = await readActiveCompanyId(env);
  if (activeCompanyId === null) return;
  if (expectedCompanyId && activeCompanyId !== normalizedCompanyId(expectedCompanyId)) return;
  try {
    await unlink(path);
  } catch (error) {
    if (!isRecordValue(error) || error.code !== "ENOENT") throw error;
  }
}
