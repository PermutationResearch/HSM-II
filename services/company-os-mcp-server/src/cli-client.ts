import { homedir } from "node:os";
import { join } from "node:path";

import { CompanyOsMcpClient, resolveConfig } from "./client.js";
import { loadCompanyOsAuthFiles } from "./auth-files.js";
import {
  CompanyOsCliAuth,
  LoopbackBrowserAuthorization,
  PrivateFileCredentialStore,
  SystemKeychainCredentialStore,
  type CliLoginInput,
} from "./cli-auth.js";

export interface CliAuthService {
  login(input?: CliLoginInput): Promise<Record<string, unknown>>;
  loginDevice(input?: CliLoginInput): Promise<Record<string, unknown>>;
  status(): Promise<Record<string, unknown>>;
  logout(): Promise<Record<string, unknown>>;
  access(options?: {
    requireRemote?: boolean;
    requireLocal?: boolean;
    localHost?: () => { apiBase: string; bearerToken: string };
    rejectAccessToken?: string;
  }): Promise<{ accessToken: string; apiBase: string; companyId: string; principal: string; scopes?: string[] }>;
}

function mcpCredentialPath(): string {
  if (process.platform === "darwin") return join(homedir(), "Library", "Application Support", "Company OS", "mcp-refresh.json");
  if (process.platform === "win32") return join(process.env.LOCALAPPDATA || join(homedir(), "AppData", "Local"), "Company OS", "mcp-refresh.json");
  return join(process.env.XDG_STATE_HOME || join(homedir(), ".local", "state"), "companyos", "mcp-refresh.json");
}

export function defaultCliAuth(openBrowser = true): CompanyOsCliAuth {
  return new CompanyOsCliAuth({
    credentialStore: process.platform === "darwin"
      ? new PrivateFileCredentialStore()
      : new SystemKeychainCredentialStore(),
    mcpCredentialStore: new PrivateFileCredentialStore(mcpCredentialPath()),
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
  const configured = resolveConfig(env);
  // Explicit process credentials are intentional operator overrides. A saved
  // CLI session otherwise takes precedence over old desktop/host bindings.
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
  try {
    const access = await authService.access();
    return new CompanyOsMcpClient({
      apiBase: access.apiBase,
      bearerToken: access.accessToken,
      principalToken: access.accessToken,
      principalCompanyId: access.companyId,
      defaultCompanyId: access.companyId,
      actor: access.principal,
      renewAuth: async (rejected) => {
        const renewed = await authService.access({ rejectAccessToken: rejected.principalToken });
        if (renewed.companyId !== access.companyId || renewed.apiBase !== access.apiBase) {
          throw new Error("The Company OS CLI session changed during this command; run it again.");
        }
        return { bearerToken: renewed.accessToken, principalToken: renewed.accessToken };
      },
    });
  } catch (error) {
    if (!(error instanceof Error) || error.message !== "Not logged in. Run `companyos login` first.") {
      throw error;
    }
  }
  // Legacy local installations may have a private host binding without a CLI
  // session. It remains a fallback, never an override of fresh CLI authority.
  loadCompanyOsAuthFiles(env);
  const fallback = resolveConfig(env);
  if (!fallback.bearerToken && !fallback.principalToken) {
    throw new Error("Not logged in. Run `companyos login` first.");
  }
  return new CompanyOsMcpClient({
    apiBase: fallback.apiBase,
    bearerToken: fallback.bearerToken,
    principalToken: fallback.principalToken,
    principalCompanyId: fallback.principalCompanyId,
    defaultCompanyId: fallback.defaultCompanyId,
    actor: fallback.actor,
    approvalMode: fallback.approvalMode,
  });
}
