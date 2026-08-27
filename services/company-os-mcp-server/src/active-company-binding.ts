import { randomUUID } from "node:crypto";
import { chmod, lstat, mkdir, rename, writeFile } from "node:fs/promises";
import { lstatSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const ACTIVE_SCHEMA = "hsm.company_os.active_company.v1";

type MutableEnv = Record<string, string | undefined>;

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

export function activeCompanyAuthHome(env: MutableEnv = process.env): string {
  return resolve(env.HSM_COMPANY_OS_AUTH_HOME ?? join(homedir(), ".hsmii"));
}

function parseEnvironmentFile(raw: string): Map<string, string> {
  const values = new Map<string, string>();
  for (const sourceLine of raw.split(/\r?\n/)) {
    const line = sourceLine.trim();
    if (!line || line.startsWith("#")) continue;
    const separator = line.indexOf("=");
    if (separator <= 0) continue;
    values.set(line.slice(0, separator).trim(), line.slice(separator + 1).trim());
  }
  return values;
}

function readPrivateFile(path: string): string | null {
  let stat;
  try {
    stat = lstatSync(path);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return null;
    throw error;
  }
  if (!stat.isFile() || stat.isSymbolicLink()) {
    throw new Error(`Company OS credential file must be a regular non-symlink file: ${path}`);
  }
  if ((stat.mode & 0o077) !== 0) {
    throw new Error(`Company OS credential file must have mode 0600: ${path}`);
  }
  if (typeof process.getuid === "function" && stat.uid !== process.getuid()) {
    throw new Error(`Company OS credential file must be owned by the current user: ${path}`);
  }
  return readFileSync(path, "utf8");
}

async function ensurePrivateDirectory(path: string): Promise<void> {
  await mkdir(path, { recursive: true, mode: 0o700 });
  const stat = await lstat(path);
  if (!stat.isDirectory() || stat.isSymbolicLink()) {
    throw new Error(`Company OS auth directory is unsafe: ${path}`);
  }
  if (typeof process.getuid === "function" && stat.uid !== process.getuid()) {
    throw new Error(`Company OS auth directory must be owned by the current user: ${path}`);
  }
  await chmod(path, 0o700);
}

async function writePrivateFile(path: string, contents: string): Promise<void> {
  await ensurePrivateDirectory(resolve(path, ".."));
  try {
    const stat = await lstat(path);
    if (!stat.isFile() || stat.isSymbolicLink()) {
      throw new Error(`refusing unsafe Company OS credential path: ${path}`);
    }
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
  }
  const temporary = `${path}.tmp.${process.pid}.${randomUUID()}`;
  await writeFile(temporary, contents, { encoding: "utf8", flag: "wx", mode: 0o600 });
  await chmod(temporary, 0o600);
  await rename(temporary, path);
}

export function readActiveCompanyBinding(env: MutableEnv = process.env): {
  companyId: string;
  principalToken: string;
} | null {
  const authHome = activeCompanyAuthHome(env);
  const activeRaw = readPrivateFile(join(authHome, "company-os-active-company.env"));
  if (activeRaw === null) return null;
  const active = parseEnvironmentFile(activeRaw);
  if (active.get("HSM_ACTIVE_COMPANY_SCHEMA") !== ACTIVE_SCHEMA) {
    throw new Error("active Company OS selection has an unsupported schema");
  }
  const companyId = normalizedCompanyId(active.get("HSM_COMPANY_ID") ?? "");
  const bindingRaw = readPrivateFile(join(authHome, "company-os-tenants", `${companyId}.env`));
  if (bindingRaw === null) throw new Error("active Company OS selection has no tenant credential binding");
  const binding = parseEnvironmentFile(bindingRaw);
  const boundCompanyId = normalizedCompanyId(binding.get("HSM_COMPANY_ID") ?? "");
  if (boundCompanyId !== companyId) {
    throw new Error("active Company OS selection contradicts its tenant credential binding");
  }
  return {
    companyId,
    principalToken: validatedPrincipalToken(binding.get("HSM_PRINCIPAL_TOKEN") ?? ""),
  };
}

export async function persistActiveCompanyBinding(
  companyIdValue: string,
  principalTokenValue: string,
  env: MutableEnv = process.env,
): Promise<void> {
  const companyId = normalizedCompanyId(companyIdValue);
  const principalToken = validatedPrincipalToken(principalTokenValue);
  const authHome = activeCompanyAuthHome(env);
  await ensurePrivateDirectory(authHome);
  await writePrivateFile(
    join(authHome, "company-os-tenants", `${companyId}.env`),
    `HSM_COMPANY_ID=${companyId}\nHSM_PRINCIPAL_TOKEN=${principalToken}\n`,
  );
  await writePrivateFile(
    join(authHome, "company-os-active-company.env"),
    `HSM_ACTIVE_COMPANY_SCHEMA=${ACTIVE_SCHEMA}\nHSM_COMPANY_ID=${companyId}\n`,
  );
}
