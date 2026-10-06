import { createCompanyOsToolHandlers, type CompanyOsMcpClient } from "./client.js";
import { readActiveCompanyBinding } from "./active-company-binding.js";
import {
  cliCredentialSource,
  defaultCliAuth,
  resolveCliClient,
  type CliAuthService,
  type CliCredentialSource,
} from "./cli-client.js";

export type CliDoctorCheck = { id: string; ok: boolean; reason: string };
export type CliDoctorReport = { ok: boolean; checks: CliDoctorCheck[]; server: unknown };

export interface CliDoctorDeps {
  client?: CompanyOsMcpClient;
  auth?: CliAuthService;
  readBinding?: () => { companyId: string; principalToken: string } | null;
  credentialSource?: () => CliCredentialSource;
}

function failureMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function objectValue(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

async function credentialsCheck(
  auth: CliAuthService,
  credentialSource: () => CliCredentialSource,
): Promise<CliDoctorCheck> {
  const source = credentialSource();
  if (source === "environment") {
    return { id: "credentials", ok: true, reason: "effective credential source: environment (host validity checked below)" };
  }
  if (source === "auth_files") {
    return { id: "credentials", ok: true, reason: "effective credential source: Company OS auth files (host validity checked below)" };
  }
  let keychainFailure: string | undefined;
  try {
    const status = await auth.status();
    if (status.authenticated === true) {
      const principal = typeof status.principal === "string" ? status.principal : "unknown principal";
      const store = typeof status.credential_store === "string" ? status.credential_store : "unknown store";
      return { id: "credentials", ok: true, reason: `authenticated as ${principal} via ${store}` };
    }
  } catch (error) {
    keychainFailure = failureMessage(error);
  }
  if (keychainFailure !== undefined) {
    return { id: "credentials", ok: false, reason: `credential check failed: ${keychainFailure}` };
  }
  return { id: "credentials", ok: false, reason: "not logged in; run `company-os login`" };
}

function bindingCheck(readBinding: () => { companyId: string; principalToken: string } | null): CliDoctorCheck {
  try {
    const binding = readBinding();
    if (binding) {
      return { id: "active_company_binding", ok: true, reason: `active company ${binding.companyId}` };
    }
    return {
      id: "active_company_binding",
      ok: false,
      reason: "no active company selection; run `company-os company use <id-or-slug>`",
    };
  } catch (error) {
    return { id: "active_company_binding", ok: false, reason: `binding check failed: ${failureMessage(error)}` };
  }
}

export async function runCliDoctor(
  command: { companyId?: string; limit?: number },
  deps: CliDoctorDeps = {},
): Promise<CliDoctorReport> {
  const auth = deps.auth ?? defaultCliAuth();
  const checks: CliDoctorCheck[] = [
    await credentialsCheck(auth, deps.credentialSource ?? cliCredentialSource),
    bindingCheck(deps.readBinding ?? readActiveCompanyBinding),
  ];

  let tools: ReturnType<typeof createCompanyOsToolHandlers> | undefined;
  let resolutionFailure = "";
  try {
    tools = createCompanyOsToolHandlers(deps.client ?? (await resolveCliClient(auth)));
  } catch (error) {
    resolutionFailure = failureMessage(error);
  }

  if (!tools) {
    checks.push({ id: "server_health", ok: false, reason: `no authenticated client: ${resolutionFailure}` });
  } else {
    try {
      await tools.company_os_health();
      checks.push({ id: "server_health", ok: true, reason: "canonical health route responded" });
    } catch (error) {
      checks.push({ id: "server_health", ok: false, reason: `health route failed: ${failureMessage(error)}` });
    }
  }

  let server: unknown = null;
  if (!tools) {
    checks.push({ id: "authoritative_doctor", ok: false, reason: `no authenticated client: ${resolutionFailure}` });
  } else {
    try {
      server = await tools.company_os_operator_utility({
        company_id: command.companyId,
        utility: "doctor",
        limit: command.limit,
      });
      const payload = objectValue(server);
      const serverChecks = Array.isArray(payload?.checks) ? payload.checks : [];
      const failing = serverChecks.filter((check) => objectValue(check)?.ok !== true).length;
      if (serverChecks.length === 0) {
        checks.push({ id: "authoritative_doctor", ok: false, reason: "authoritative doctor returned no checks" });
      } else if (failing > 0) {
        checks.push({
          id: "authoritative_doctor",
          ok: false,
          reason: `${failing} authoritative check(s) failing; see the server payload`,
        });
      } else {
        checks.push({
          id: "authoritative_doctor",
          ok: true,
          reason: `${serverChecks.length} authoritative checks passed`,
        });
      }
    } catch (error) {
      checks.push({
        id: "authoritative_doctor",
        ok: false,
        reason: `authoritative doctor failed: ${failureMessage(error)}`,
      });
    }
  }

  return { ok: checks.every((check) => check.ok), checks, server };
}
