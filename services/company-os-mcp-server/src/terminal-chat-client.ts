import { lstatSync, readFileSync } from "node:fs";
import { isIP } from "node:net";
import { join } from "node:path";

import { activeCompanyAuthHome, readActiveCompanyBinding } from "./active-company-binding.js";
import { CompanyOsMcpClient } from "./client.js";
import type { CliAuthService } from "./cli-client.js";

type Env = Record<string, string | undefined>;

function localHostOrigin(env: Env): string {
  const parsed = new URL(env.HSM_COMPANY_API_BASE ?? "http://127.0.0.1:3847");
  const host = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "");
  const loopback = host === "localhost" || host === "::1" || (isIP(host) === 4 && host.startsWith("127."));
  if (!loopback || !["http:", "https:"].includes(parsed.protocol)
      || parsed.username || parsed.password || parsed.pathname !== "/" || parsed.search || parsed.hash) {
    throw new Error("Local terminal chat requires a loopback Company OS host origin");
  }
  return parsed.origin;
}

function localTransportBearer(env: Env, authHome: string): string {
  const explicit = env.HSM_COMPANY_API_BEARER_TOKEN?.trim();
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
): Promise<{ client: CompanyOsMcpClient; companyId: string }> {
  const localEnv = {
    ...env,
    HSM_COMPANY_OS_AUTH_HOME: env.HSM_COMPANY_OS_AUTH_HOME ?? env.HSMII_HOME,
  };
  const binding = readActiveCompanyBinding(localEnv);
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

  let access: Awaited<ReturnType<CliAuthService["access"]>>;
  try {
    access = await authService.access({ requireRemote: true });
  } catch (error) {
    if (error instanceof Error && error.message === "Not logged in. Run `companyos login` first.") {
      throw new Error("No active local Company OS company. Select a company in Zeron, or log in to a remote Company OS host.");
    }
    throw error;
  }
  if (!access.scopes?.includes("company_os:tools")) {
    throw new Error("Your remote Company OS login needs the company_os:tools scope for AgentChat.");
  }
  return {
    companyId: access.companyId,
    client: new CompanyOsMcpClient({
      apiBase: access.apiBase,
      bearerToken: access.accessToken,
      principalToken: access.accessToken,
      principalCompanyId: access.companyId,
      defaultCompanyId: access.companyId,
      actor: access.principal,
    }),
  };
}
