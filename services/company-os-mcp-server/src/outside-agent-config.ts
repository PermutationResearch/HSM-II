import { resolveConfig, type Env, type CompanyOsMcpConfig } from "./client.js";

export type OutsideAgentConfig = {
  host: string;
  port: number;
  path: string;
  resource: string;
  issuer: string;
  consoleOrigin: string;
  companyId: string;
  deviceId?: string;
  desktopExecutable: string;
  ipcPort?: string;
  origins: string[];
  hostConfig: CompanyOsMcpConfig;
};

export function outsideUrl(value: string, originOnly = false): URL {
  const url = new URL(value);
  const loopback = ["127.0.0.1", "localhost", "[::1]"].includes(url.hostname);
  if (url.protocol !== "https:" && !(url.protocol === "http:" && loopback)) {
    throw new Error("Outside-agent URLs require HTTPS, or HTTP on loopback");
  }
  if (url.username || url.password || url.search || url.hash || (originOnly && url.pathname !== "/")) {
    throw new Error("Outside-agent URL must not contain credentials, query, or fragment");
  }
  return url;
}

export function resolveOutsideAgentConfig(env: Env = process.env): OutsideAgentConfig {
  const hostConfig = resolveConfig(env);
  const companyId = hostConfig.defaultCompanyId;
  if (!companyId || hostConfig.principalCompanyId !== companyId || !hostConfig.principalToken) {
    throw new Error("Outside agents require a company-bound Company OS bridge principal");
  }
  if (env.HSM_COMPANY_OS_REMOTE_MCP_COMPANY_ID && env.HSM_COMPANY_OS_REMOTE_MCP_COMPANY_ID !== companyId) {
    throw new Error("Outside-agent resource company must match its bridge principal binding");
  }
  if (env.HSM_COMPANY_OS_REMOTE_MCP_TOKEN || env.HSM_COMPANY_OS_REMOTE_MCP_OAUTH_ISSUER) {
    throw new Error("company_os authentication cannot be combined with legacy remote MCP authentication");
  }
  const resource = outsideUrl(env.HSM_COMPANY_OS_REMOTE_MCP_RESOURCE ?? "http://127.0.0.1:3853/mcp");
  const consoleUrl = outsideUrl(env.HSM_COMPANY_OS_CONSOLE_ORIGIN ?? "http://127.0.0.1:3050", true);
  const port = Number(env.HSM_COMPANY_OS_REMOTE_MCP_PORT ?? (resource.port || "3853"));
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error("Invalid outside-agent port");
  const origins = (env.HSM_COMPANY_OS_REMOTE_MCP_ALLOWED_ORIGINS ?? "").split(",").filter(Boolean)
    .map((value) => outsideUrl(value.trim(), true).origin);
  return {
    host: env.HSM_COMPANY_OS_REMOTE_MCP_HOST ?? "127.0.0.1",
    port,
    path: resource.pathname,
    resource: resource.href,
    issuer: resource.origin,
    consoleOrigin: consoleUrl.origin,
    companyId,
    deviceId: env.HSM_COMPANY_OS_OUTSIDE_AGENT_DEVICE_ID,
    desktopExecutable: env.HSM_COMPANY_OS_OUTSIDE_AGENT_DESKTOP_EXECUTABLE ?? "company-os-desktop",
    ipcPort: env.ZERON_IPC_PORT,
    origins,
    hostConfig: { ...hostConfig, approvalMode: "strict" },
  };
}

export type OutsideAgentGrant = {
  id: string;
  company_id: string;
  client_id: string;
  mode: "read_only" | "manage_chats";
  project_ids: string[] | null;
  device_id: string;
  sandbox: "workspace-write";
};

export const OUTSIDE_READ_TOOLS = new Set([
  "list_devices", "list_projects", "list_harnesses", "list_models", "list_chats", "get_chat", "read_chat", "wait_for_turn",
]);
export const OUTSIDE_WRITE_TOOLS = new Set(["create_chat", "send_message", "interrupt_chat", "archive_chat"]);
export function outsideToolAllowed(grant: OutsideAgentGrant, tool: string): boolean {
  return OUTSIDE_READ_TOOLS.has(tool) || (grant.mode === "manage_chats" && OUTSIDE_WRITE_TOOLS.has(tool));
}

export function parseOutsideGrant(value: unknown, config: Pick<OutsideAgentConfig, "companyId" | "deviceId">): OutsideAgentGrant {
  if (!value || typeof value !== "object") throw new Error("Invalid outside-agent grant");
  const grant = value as OutsideAgentGrant;
  if (![grant.id, grant.client_id, grant.device_id].every((part) => typeof part === "string" && part.length > 0 && part.length <= 128)
    || grant.company_id !== config.companyId || grant.device_id !== config.deviceId
    || !["read_only", "manage_chats"].includes(grant.mode) || grant.sandbox !== "workspace-write"
    || !(grant.project_ids === null || (Array.isArray(grant.project_ids) && grant.project_ids.length <= 100
      && grant.project_ids.every((part) => typeof part === "string" && part.length > 0 && part.length <= 128)))) {
    throw new Error("Invalid or mismatched outside-agent grant");
  }
  return { id: grant.id, company_id: grant.company_id, client_id: grant.client_id, mode: grant.mode,
    project_ids: grant.project_ids === null ? null : [...grant.project_ids].sort(), device_id: grant.device_id, sandbox: grant.sandbox };
}
