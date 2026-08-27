import { CompanyOsMcpClient, resolveConfig } from "./client.js";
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

export async function resolveCliClient(authService: CliAuthService): Promise<CompanyOsMcpClient> {
  const configured = resolveConfig();
  if (configured.bearerToken || configured.principalToken) {
    return new CompanyOsMcpClient();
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
