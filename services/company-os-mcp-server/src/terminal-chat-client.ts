import { lstatSync, readFileSync } from "node:fs";
import { isIP } from "node:net";
import { join } from "node:path";

import { activeCompanyAuthHome, readActiveCompanyBinding } from "./active-company-binding.js";
import { CompanyOsMcpApiError, CompanyOsMcpClient, resolveConfig } from "./client.js";
import type { CliAuthService } from "./cli-client.js";

type Env = Record<string, string | undefined>;
const GOVERNED_TERMINAL_API_BASE = "http://127.0.0.1:3847";

function localHostOrigin(env: Env): string {
  const parsed = new URL(resolveConfig(env).apiBase);
  const host = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "");
  const loopback = host === "localhost" || host === "::1" || (isIP(host) === 4 && host.startsWith("127."));
  if (!loopback || !["http:", "https:"].includes(parsed.protocol)
      || parsed.username || parsed.password || parsed.pathname !== "/" || parsed.search || parsed.hash) {
    throw new Error("Local terminal chat requires a loopback Company OS host origin");
  }
  return parsed.origin;
}

function localTransportBearer(env: Env, authHome: string, cliBound = false): string {
  // OMP may pass an ambient bearer from another host session. A CLI-bound
  // connection must use this host's private transport credential instead.
  const explicit = cliBound ? undefined : env.HSM_COMPANY_API_BEARER_TOKEN?.trim();
  if (explicit) return explicit;
  const path = env.HSM_COMPANY_API_BEARER_FILE ?? join(authHome, "company-os-api.bearer");
  let stat;
  try {
    stat = lstatSync(path);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") {
      throw new Error("Local Company OS transport credential is missing; start the Company OS host");
    }
    throw error;
  }
  if (!stat.isFile() || stat.isSymbolicLink() || (stat.mode & 0o077) !== 0
      || (typeof process.getuid === "function" && stat.uid !== process.getuid())) {
    throw new Error("Local Company OS transport credential must be a private file owned by this user");
  }
  const bearer = readFileSync(path, "utf8").trim();
  if (!bearer || bearer.length > 512 || /\s/.test(bearer)) {
    throw new Error("Local Company OS transport credential is invalid");
  }
  return bearer;
}

export async function resolveTerminalChatClient(
  authService: CliAuthService,
  env: Env = process.env,
  options: { requireCliSession?: boolean } = {},
): Promise<{ client: CompanyOsMcpClient; companyId: string; session?: { principal: string; scopes: string[] } }> {
  const localEnv = {
    ...env,
    HSM_COMPANY_OS_AUTH_HOME: env.HSM_COMPANY_OS_AUTH_HOME ?? env.HSMII_HOME,
  };
  const binding = options.requireCliSession ? null : readActiveCompanyBinding(localEnv);
  let localBearer: string | undefined;
  const accessOptions = {
    requireLocal: options.requireCliSession,
    localHost: () => {
      // Admission, provider evidence, and settlement all target the managed
      // Company OS runtime. Ignore ambient aliases that could point the CLI
      // admission request at a different loopback service.
      const apiBase = options.requireCliSession ? GOVERNED_TERMINAL_API_BASE : localHostOrigin(env);
      localBearer = localTransportBearer(env, activeCompanyAuthHome(localEnv), options.requireCliSession);
      return { apiBase, bearerToken: localBearer };
    },
  };
  let access: Awaited<ReturnType<CliAuthService["access"]>> | undefined;
  try {
    access = await authService.access(accessOptions);
  } catch (error) {
    if (options.requireCliSession || !(error instanceof Error) || error.message !== "Not logged in. Run `companyos login` first.") {
      throw error;
    }
  }
  if (access) {
    if (options.requireCliSession && (!localBearer || access.apiBase !== GOVERNED_TERMINAL_API_BASE)) {
      throw new Error("Governed OMP terminal chat requires a local CLI session on the managed Company OS host");
    }
    if (!access.scopes?.includes("company_os:tools")) {
      throw new Error("Your Company OS CLI session needs the company_os:tools scope for AgentChat.");
    }
    if (localBearer && binding && access.companyId !== binding.companyId) {
      throw new Error("The local CLI session belongs to a different company than Zeron's active company");
    }
    const bound = access;
    return {
      companyId: access.companyId,
      session: { principal: access.principal, scopes: access.scopes },
      client: new CompanyOsMcpClient({
        apiBase: access.apiBase,
        bearerToken: localBearer ?? access.accessToken,
        principalToken: access.accessToken,
        principalCompanyId: access.companyId,
        defaultCompanyId: access.companyId,
        actor: access.principal,
        // A chat outlives one access token; renew it in place on a 401.
        renewAuth: async (rejected) => {
          const renewed = await authService.access({ ...accessOptions, rejectAccessToken: rejected.principalToken });
          if (renewed.companyId !== bound.companyId || renewed.apiBase !== bound.apiBase) {
            throw new Error("The Company OS CLI session changed during this chat; start the chat again.");
          }
          return { bearerToken: localBearer ?? renewed.accessToken, principalToken: renewed.accessToken };
        },
      }),
    };
  }
  if (binding) {
    const apiBase = localHostOrigin(env);
    const bearerToken = localTransportBearer(env, activeCompanyAuthHome(localEnv));
    return {
      companyId: binding.companyId,
      client: new CompanyOsMcpClient({
        apiBase,
        bearerToken,
        principalToken: binding.principalToken,
        principalCompanyId: binding.companyId,
        defaultCompanyId: binding.companyId,
        actor: "terminal",
      }),
    };
  }
  throw new Error("No active Company OS session. Select a company in Zeron or log in to Company OS from this terminal.");
}

export async function verifyTerminalChatCompany(client: CompanyOsMcpClient, companyId: string): Promise<string> {
  let response: { company?: { id?: unknown; display_name?: unknown } };
  try {
    response = await client.get<{ company?: { id?: unknown; display_name?: unknown } }>(
      `/api/company/companies/${encodeURIComponent(companyId)}`,
      { principalCompanyId: companyId },
    );
  } catch (error) {
    if (error instanceof CompanyOsMcpApiError && error.status === 401) {
      throw new Error(`Selected company ${companyId} needs a fresh authorized CLI session. A signed-in owner or admin on an approved device must run \`company-os login --company ${companyId}\`.`);
    }
    throw error;
  }
  if (response.company?.id !== companyId || typeof response.company.display_name !== "string"
      || !response.company.display_name.trim()) {
    throw new Error("Company OS did not confirm the selected company identity");
  }
  return response.company.display_name.trim();
}
