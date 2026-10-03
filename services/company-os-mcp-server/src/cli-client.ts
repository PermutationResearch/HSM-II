import { CompanyOsMcpClient, resolveConfig } from "./client.js";
import { loadCompanyOsAuthFiles } from "./auth-files.js";
import {
  CompanyOsCliAuth,
  LoopbackBrowserAuthorization,
  SystemKeychainCredentialStore,
  type CliLoginInput,
} from "./cli-auth.js";

export interface CliAuthService {
  login(input?: CliLoginInput): Promise<Record<string, unknown>>;
  loginDevice(input?: CliLoginInput): Promise<Record<string, unknown>>;
  status(): Promise<Record<string, unknown>>;
  logout(): Promise<Record<string, unknown>>;
  access(options?: { requireRemote?: boolean }): Promise<{ accessToken: string; apiBase: string; companyId: string; principal: string; scopes?: string[] }>;
}

export function defaultCliAuth(openBrowser = true): CliAuthService {
  return new CompanyOsCliAuth({
    credentialStore: process.platform === "darwin"
      ? new PrivateFileCredentialStore()
      : new SystemKeychainCredentialStore(),
    browserAuthorization: new LoopbackBrowserAuthorization({
      openBrowser,
      onAuthorizationUrl: (url) => process.stderr.write(`Open this URL to authorize Company OS CLI:\n${url}\n`),
    }),
    onDeviceCode: (verificationUrl, userCode) => {
      process.stderr.write(`Open ${verificationUrl} and enter code ${userCode}\n`);
    },
  });
}

export type CliCredentialSource = "environment" | "auth_files" | null;

export function cliCredentialSource(env: Record<string, string | undefined> = process.env): CliCredentialSource {
  const direct = resolveConfig(env);
  if (direct.bearerToken || direct.principalToken) return "environment";
  try {
    const hydrated: Record<string, string | undefined> = { ...env };
    loadCompanyOsAuthFiles(hydrated);
    const resolved = resolveConfig(hydrated);
    if (resolved.bearerToken || resolved.principalToken) return "auth_files";
  } catch {
    // A malformed auth file means no usable non-keychain credential source.
  }
  return null;
}

export async function resolveCliClient(
  authService: CliAuthService,
  env: Record<string, string | undefined> = process.env,
): Promise<CompanyOsMcpClient> {
  let configured = resolveConfig(env);
  if (!configured.bearerToken && !configured.principalToken) {
    // Honor the same private auth files the MCP server hydrates at startup
    // (install .env service bearer, active-company binding, host binding)
    // before falling back to an interactive keychain session.
    loadCompanyOsAuthFiles(env);
    configured = resolveConfig(env);
  }
  if (configured.bearerToken || configured.principalToken) {
    return new CompanyOsMcpClient({
      apiBase: configured.apiBase,
      bearerToken: configured.bearerToken,
      principalToken: configured.principalToken,
      principalCompanyId: configured.principalCompanyId,
      defaultCompanyId: configured.defaultCompanyId,
      actor: configured.actor,
      approvalMode: configured.approvalMode,
    });
  }
  const access = await authService.access();
  return new CompanyOsMcpClient({
    apiBase: access.apiBase,
    bearerToken: access.accessToken,
    principalToken: access.accessToken,
    principalCompanyId: access.companyId,
    defaultCompanyId: access.companyId,
    actor: access.principal,
  });
}
