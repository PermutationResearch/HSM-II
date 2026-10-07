import type { IncomingMessage, ServerResponse } from "node:http";

import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";

/**
 * Customer personal-agent MCP endpoint.
 *
 * A separate, stateless endpoint beside the operator bridge: it accepts only
 * customer-agent access tokens (`hsmca_…`) issued by the company's Console
 * OAuth server, advertises that server through RFC 9728 protected-resource
 * metadata, and exposes exactly one read-only tool. The operator bearer,
 * principal token, and tool catalog are never reachable from here.
 */

export const CUSTOMER_AGENT_SCOPE = "customer:requests.read";
export const CUSTOMER_REQUEST_STATUS_TOOL = "customer_request_status";
const ACCESS_TOKEN = /^hsmca_[0-9a-f]{64}$/;

export type CustomerAgentMcpConfig = {
  /** Console issuer for this company, e.g. https://console.example/oauth/<companyId>. */
  issuer: string;
  /** Public URL of this endpoint; the RFC 9728 `resource` identifier. */
  resource: string;
  /** Request path of the endpoint on this server. */
  path: string;
};

export type CustomerAgentUpstream = {
  apiBase: string;
  apiBearerToken?: string;
  companyId: string;
};

type FetchLike = (input: string, init: RequestInit) => Promise<Response>;

export function customerAgentMetadataPaths(config: CustomerAgentMcpConfig): string[] {
  return ["/.well-known/oauth-protected-resource", `/.well-known/oauth-protected-resource${config.path}`];
}

export function customerAgentResourceMetadata(config: CustomerAgentMcpConfig) {
  return {
    resource: config.resource,
    authorization_servers: [config.issuer],
    scopes_supported: [CUSTOMER_AGENT_SCOPE],
    bearer_methods_supported: ["header"],
    resource_name: "Company OS customer request status (MCP)",
  };
}

export function customerAgentChallenge(config: CustomerAgentMcpConfig, error?: "invalid_token"): string {
  const metadataUrl = new URL(`/.well-known/oauth-protected-resource${config.path}`, config.resource).toString();
  const parts = [`resource_metadata="${metadataUrl}"`, `scope="${CUSTOMER_AGENT_SCOPE}"`];
  if (error) parts.push(`error="${error}"`);
  return `Bearer ${parts.join(", ")}`;
}

export function customerAgentToken(authorization: string | undefined): string | undefined {
  const match = /^Bearer[ \t]+(\S+)\s*$/i.exec(authorization ?? "");
  return match && ACCESS_TOKEN.test(match[1]) ? match[1] : undefined;
}

/** Read the consenting customer's requests from the host with the agent's token. */
export async function fetchCustomerRequests(
  upstream: CustomerAgentUpstream,
  token: string,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<{ status: number; body: unknown }> {
  const headers: Record<string, string> = { "x-hsm-customer-agent-token": token };
  if (upstream.apiBearerToken) headers.authorization = `Bearer ${upstream.apiBearerToken}`;
  const response = await fetchImpl(
    `${upstream.apiBase.replace(/\/+$/, "")}/api/company/companies/${upstream.companyId}/customer-agent/v1/requests`,
    { method: "GET", headers, signal: AbortSignal.timeout(15_000) },
  );
  return { status: response.status, body: await response.json().catch(() => null) };
}

function writeJson(res: ServerResponse, status: number, body: unknown, headers: Record<string, string> = {}): void {
  res.writeHead(status, { "content-type": "application/json", "cache-control": "no-store", ...headers });
  res.end(JSON.stringify(body));
}

export function writeCustomerAgentMetadata(res: ServerResponse, config: CustomerAgentMcpConfig): void {
  writeJson(res, 200, customerAgentResourceMetadata(config), { "access-control-allow-origin": "*" });
}

function unauthorized(res: ServerResponse, config: CustomerAgentMcpConfig, error?: "invalid_token"): void {
  writeJson(
    res,
    401,
    {
      jsonrpc: "2.0",
      error: { code: -32001, message: "A customer-agent access token is required" },
      id: null,
    },
    { "WWW-Authenticate": customerAgentChallenge(config, error) },
  );
}

/**
 * Handle one stateless MCP request. The token is verified against the host on
 * every request, so an expired or revoked consent stops working immediately
 * and the 401 tells the agent where to re-authorize.
 */
export type CustomerAgentMcpRequestOptions = {
  config: CustomerAgentMcpConfig;
  upstream: CustomerAgentUpstream;
  fetchImpl?: FetchLike;
  allowedHosts?: string[];
  allowedOrigins?: string[];
};

export async function handleCustomerAgentMcpRequest(
  req: IncomingMessage,
  res: ServerResponse,
  body: unknown,
  options: CustomerAgentMcpRequestOptions,
): Promise<void> {
  const { config, upstream } = options;
  const fetchImpl = options.fetchImpl ?? globalThis.fetch;
  const authorization = Array.isArray(req.headers.authorization)
    ? req.headers.authorization[0]
    : req.headers.authorization;
  const token = customerAgentToken(authorization);
  if (!token) {
    unauthorized(res, config);
    return;
  }
  if (req.method !== "POST") {
    writeJson(res, 405, { error: "method_not_allowed" }, { Allow: "POST" });
    return;
  }
  const probe = await fetchCustomerRequests(upstream, token, fetchImpl);
  if (probe.status === 401 || probe.status === 403) {
    unauthorized(res, config, "invalid_token");
    return;
  }
  if (probe.status !== 200) {
    writeJson(res, 503, { error: "temporarily_unavailable" });
    return;
  }

  const server = new McpServer({ name: "company-os-customer-agent", version: "0.1.0" });
  server.registerTool(
    CUSTOMER_REQUEST_STATUS_TOOL,
    {
      title: "Your request status",
      description:
        "List the signed-in customer's own requests with this company (maintenance, support, and others) and the state of any work on them. Read-only.",
      annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
    },
    async () => {
      const result = await fetchCustomerRequests(upstream, token, fetchImpl);
      if (result.status !== 200) {
        return {
          isError: true,
          content: [{ type: "text", text: "Access to this customer's requests has ended. Reconnect to continue." }],
        };
      }
      return { content: [{ type: "text", text: JSON.stringify(result.body) }] };
    },
  );
  const allowedHosts = options.allowedHosts ?? [];
  const allowedOrigins = options.allowedOrigins ?? [];
  const transport = new StreamableHTTPServerTransport({
    sessionIdGenerator: undefined,
    allowedHosts: allowedHosts.length > 0 ? allowedHosts : undefined,
    allowedOrigins: allowedOrigins.length > 0 ? allowedOrigins : undefined,
    enableDnsRebindingProtection: allowedHosts.length > 0 || allowedOrigins.length > 0,
  });
  res.on("close", () => {
    void transport.close();
    void server.close();
  });
  await server.connect(transport);
  await transport.handleRequest(req, res, body);
}
