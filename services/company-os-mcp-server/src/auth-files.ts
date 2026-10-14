import { lstatSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { readActiveCompanyBinding } from "./active-company-binding.js";

type MutableEnv = Record<string, string | undefined>;
type LoadAuthOptions = { refreshHostBinding?: boolean };

function readPrivateFile(path: string): string | undefined {
  let stat;
  try {
    stat = lstatSync(path);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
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

function envValue(raw: string, key: string): string | undefined {
  const prefix = `${key}=`;
  for (const line of raw.split(/\r?\n/)) {
    if (line.startsWith(prefix)) return line.slice(prefix.length).trim() || undefined;
  }
  return undefined;
}

function requiredString(value: unknown, label: string): string {
  if (typeof value !== "string" || value.trim() === "") {
    throw new Error(`Company OS host binding is missing ${label}`);
  }
  return value;
}

export function loadCompanyOsAuthFiles(
  env: MutableEnv = process.env,
  options: LoadAuthOptions = {},
): { service_bearer_loaded: boolean; host_binding_loaded: boolean } {
  const explicitAuthHome = env.HSM_COMPANY_OS_AUTH_HOME
    ?? env.HSMII_HOME
    ?? env.COMPANY_OS_INSTALL_DIR;
  const authDir = resolve(explicitAuthHome ?? join(homedir(), ".hsm-ii"));
  let serviceBearerLoaded = false;
  let hostBindingLoaded = false;

  if (!env.HSM_COMPANY_API_BEARER_TOKEN) {
    const installEnv = readPrivateFile(join(authDir, ".env"));
    const serviceBearer = installEnv ? envValue(installEnv, "COMPANY_OS_API_TOKEN") : undefined;
    if (serviceBearer) {
      env.HSM_COMPANY_API_BEARER_TOKEN = serviceBearer;
      serviceBearerLoaded = true;
    }
  }

  // The broker resolves a run's worker binding separately from the selected
  // human binding. Refresh that exact protected file on every MCP call;
  // replacing it with the human selection changes the admitted authority.
  const explicitBindingPath = env.HSM_COMPANY_OS_BINDING_FILE?.trim();
  if (explicitBindingPath) {
    const raw = readPrivateFile(resolve(explicitBindingPath));
    if (raw === undefined) throw new Error("Explicit Company OS binding file is missing");
    const companyId = requiredString(envValue(raw, "HSM_COMPANY_ID"), "explicit company_id");
    if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(companyId)) {
      throw new Error("Explicit Company OS binding has an invalid company_id");
    }
    const principalToken = requiredString(envValue(raw, "HSM_PRINCIPAL_TOKEN"), "explicit principal credential");
    env.HSM_COMPANY_ID = companyId;
    env.HSM_COMPANY_PRINCIPAL_COMPANY_ID = companyId;
    env.HSM_COMPANY_PRINCIPAL_TOKEN = principalToken;
    const principal = envValue(raw, "HSM_PRINCIPAL");
    if (principal) env.COMPANY_OS_ACTOR = principal;
    return { service_bearer_loaded: serviceBearerLoaded, host_binding_loaded: true };
  }

  if (!env.HSM_COMPANY_PRINCIPAL_TOKEN || options.refreshHostBinding) {
    const activeBinding = readActiveCompanyBinding(
      explicitAuthHome
        ? { ...env, HSM_COMPANY_OS_AUTH_HOME: authDir }
        : env,
    );
    if (activeBinding) {
      env.HSM_COMPANY_ID = activeBinding.companyId;
      env.HSM_COMPANY_PRINCIPAL_COMPANY_ID = activeBinding.companyId;
      env.HSM_COMPANY_PRINCIPAL_TOKEN = activeBinding.principalToken;
      hostBindingLoaded = true;
    } else {
      const rawBinding = readPrivateFile(join(authDir, "company-os-host.binding.json"));
      if (rawBinding) {
        let parsed: unknown;
        try {
          parsed = JSON.parse(rawBinding);
        } catch (error) {
          throw new Error(`Company OS host binding is invalid JSON: ${String(error)}`);
        }
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          throw new Error("Company OS host binding root must be an object");
        }
        const binding = parsed as Record<string, unknown>;
        if (binding.schema !== "hsm.company_os.host_binding.v1") {
          throw new Error("Company OS host binding has an unsupported schema");
        }
        const companyId = requiredString(binding.company_id, "company_id");
        if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(companyId)) {
          throw new Error("Company OS host binding has an invalid company_id");
        }
        const principal = requiredString(binding.principal, "principal");
        const principalSecret = requiredString(binding.principal_token, "principal credential");
        if (options.refreshHostBinding) {
          env.HSM_COMPANY_ID = companyId;
          env.HSM_COMPANY_PRINCIPAL_COMPANY_ID = companyId;
        } else {
          env.HSM_COMPANY_ID ??= companyId;
          env.HSM_COMPANY_PRINCIPAL_COMPANY_ID ??= companyId;
        }
        env.HSM_COMPANY_PRINCIPAL_TOKEN = principalSecret;
        if (options.refreshHostBinding) env.COMPANY_OS_ACTOR = principal;
        else env.COMPANY_OS_ACTOR ??= principal;
        hostBindingLoaded = true;
      }
    }
  }

  return { service_bearer_loaded: serviceBearerLoaded, host_binding_loaded: hostBindingLoaded };
}
