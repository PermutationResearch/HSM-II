import { CompanyOsMcpClient } from "./client.js";
import { parseOutsideGrant, type OutsideAgentConfig, type OutsideAgentGrant } from "./outside-agent-config.js";

export interface OutsideAgentHost {
  request<T = Record<string, unknown>>(method: "GET" | "POST", path: string, body?: unknown): Promise<T>;
  introspect(token: string): Promise<OutsideAgentGrant | undefined>;
}

export function createOutsideAgentHost(config: OutsideAgentConfig): OutsideAgentHost {
  const client = new CompanyOsMcpClient(config.hostConfig);
  const base = `/api/company/companies/${encodeURIComponent(config.companyId)}/human-access/outside-agents`;
  const request: OutsideAgentHost["request"] = (method, path, body) => client.request(method, `${base}${path}`, {
    body, principalCompanyId: config.companyId,
  });
  return {
    request,
    async introspect(token) {
      const result = await request<{ active: boolean; grant?: unknown }>("POST", "/introspect", { token });
      return result.active ? parseOutsideGrant(result.grant, config) : undefined;
    },
  };
}
