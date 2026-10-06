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
  access(): Promise<{ accessToken: string; apiBase: string; companyId: string; principal: string }>;
}

export function defaultCliAuth(openBrowser = true): CliAuthService {
  return new CompanyOsCliAuth({
    credentialStore: new SystemKeychainCredentialStore(),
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

function sourceLabel(source: Exclude<CliCredentialSource, null>): string {
  return source === "environment" ? "environment credentials" : "Company OS auth files";
}

export function describeCliLogin(
  result: Record<string, unknown>,
  env: Record<string, string | undefined> = process.env,
): Record<string, unknown> {
  const source = cliCredentialSource(env);
  return source
    ? {
        ...result,
        effective_credential_source: source,
        effective_source_note: `CLI commands currently use ${sourceLabel(source)} before the OS keychain session`,
      }
    : { ...result, effective_credential_source: "os_keychain" };
}

export async function cliAuthStatus(
  authService: CliAuthService,
  env: Record<string, string | undefined> = process.env,
): Promise<Record<string, unknown>> {
  const source = cliCredentialSource(env);
  if (source) {
    return {
      authenticated: null,
      credential_configured: true,
      credential_validated: false,
      effective_credential_source: source,
      message: `${sourceLabel(source)} are configured for CLI commands; status has not verified them against the host`,
    };
  }
  const status = await authService.status();
  return {
    ...status,
    effective_credential_source: status.authenticated === true ? "os_keychain" : null,
  };
}

export async function cliAuthLogout(
  authService: CliAuthService,
  env: Record<string, string | undefined> = process.env,
): Promise<Record<string, unknown>> {
  const result = await authService.logout();
  const source = cliCredentialSource(env);
  if (!source) return { ...result, effective_credential_source: null };
  return {
    ...result,
    authenticated: null,
    credential_configured: true,
    effective_credential_source: source,
    message: `Logout applies to the OS keychain session; CLI commands still use ${sourceLabel(source)} until that source is removed`,
  };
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
    const hydrated = { ...env };
    loadCompanyOsAuthFiles(hydrated);
    configured = resolveConfig(hydrated);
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
