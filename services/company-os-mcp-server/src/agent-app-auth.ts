import { createHash } from "node:crypto";

/**
 * Outside-agent ("agent app") sign-in for the remote MCP endpoint, per MCP
 * authorization 2026-07-28: this bridge is the protected resource, the
 * Company OS Console is the authorization server, and the Rust host's
 * introspection route says whether a presented access token is a live
 * agent-app session issued for exactly this resource.
 */
export type AgentAppAuthConfig = {
  /** Authorization server issuer (the Console origin). */
  issuer: string;
  /** Canonical resource identifier: this endpoint's public URL. */
  resource: string;
  /** MCP endpoint path the resource names. */
  path: string;
  /** Accept the operator's shared bearer as well (off unless explicitly enabled). */
  allowSharedToken: boolean;
};

export type AgentAppPrincipal = {
  /** The `agent-app-*` principal name; tool calls are attributed to it. */
  subject: string;
  sessionId: string;
  clientId: string;
  clientName?: string;
  scopes: string[];
  /** The verified access token, forwarded to this bridge's own host. */
  accessToken: string;
  /** Unix seconds. */
  expiresAt?: number;
};

export const AGENT_APP_SCOPES = [
  "company_os:connectors",
  "company_os:customers",
  "company_os:memory",
  "company_os:tasks",
  "company_os:tools",
  "company_os:validation",
  "company_os:workspace_files",
] as const;

/** RFC 9728 §3: the path-inserted well-known URI for this resource. */
export function agentAppMetadataPath(config: AgentAppAuthConfig): string {
  return `/.well-known/oauth-protected-resource${config.path}`;
}

export function agentAppMetadataUrl(config: AgentAppAuthConfig): string {
  return new URL(agentAppMetadataPath(config), config.resource).toString();
}

export function agentAppResourceMetadata(config: AgentAppAuthConfig) {
  return {
    resource: config.resource,
    authorization_servers: [config.issuer],
    scopes_supported: [...AGENT_APP_SCOPES],
    bearer_methods_supported: ["header"],
    resource_name: "Company OS (MCP)",
  };
}

/** RFC 6750 §3 challenge pointing at the RFC 9728 metadata. */
export function agentAppChallenge(config: AgentAppAuthConfig, error?: "invalid_token"): string {
  const parts = [`resource_metadata="${agentAppMetadataUrl(config)}"`];
  if (error) parts.unshift(`error="${error}"`);
  return `Bearer ${parts.join(", ")}`;
}

type Fetch = (input: string, init: RequestInit) => Promise<Response>;

export type AgentAppIntrospector = (token: string) => Promise<AgentAppPrincipal | undefined>;

const CACHE_MS = 30_000;
const CACHE_ENTRIES = 1_024;

/**
 * Verify tokens against the host. A positive answer is cached for at most 30
 * seconds (and never past the token's expiry), so a revoked session stops
 * within that window; negative answers are not cached.
 */
export function createAgentAppIntrospector(options: {
  config: AgentAppAuthConfig;
  apiBase: string;
  apiBearerToken?: string;
  companyId: string;
  fetchImpl?: Fetch;
  now?: () => number;
}): AgentAppIntrospector {
  const fetchImpl: Fetch = options.fetchImpl ?? ((input, init) => fetch(input, init));
  const now = options.now ?? Date.now;
  const cache = new Map<string, { until: number; principal: AgentAppPrincipal }>();
  const endpoint = `${options.apiBase.replace(/\/+$/, "")}/api/company/agent-app-auth/introspect`;
  return async (token) => {
    if (!/^[A-Za-z0-9_-]{32,512}$/.test(token)) return undefined;
    const key = createHash("sha256").update(token).digest("hex");
    const cached = cache.get(key);
    if (cached && cached.until > now()) return cached.principal;
    cache.delete(key);
    const headers: Record<string, string> = { "content-type": "application/json", accept: "application/json" };
    if (options.apiBearerToken) headers.authorization = `Bearer ${options.apiBearerToken}`;
    const response = await fetchImpl(endpoint, {
      method: "POST",
      headers,
      body: JSON.stringify({ company_id: options.companyId, token, resource: options.config.resource }),
    });
    if (!response.ok) {
      throw new Error(`agent app introspection failed with HTTP ${response.status}`);
    }
    const body = (await response.json()) as Record<string, unknown>;
    if (body.active !== true || typeof body.sub !== "string" || typeof body.client_id !== "string") {
      return undefined;
    }
    if (body.aud !== options.config.resource) return undefined;
    const expiresAt = typeof body.exp === "number" ? body.exp : undefined;
    if (expiresAt !== undefined && expiresAt * 1_000 <= now()) return undefined;
    const principal: AgentAppPrincipal = {
      subject: body.sub,
      sessionId: typeof body.session_id === "string" ? body.session_id : body.sub,
      clientId: body.client_id,
      clientName: typeof body.client_name === "string" ? body.client_name : undefined,
      scopes: typeof body.scope === "string" ? body.scope.split(" ").filter(Boolean) : [],
      accessToken: token,
      expiresAt,
    };
    if (cache.size >= CACHE_ENTRIES) {
      const oldest = cache.keys().next().value;
      if (oldest !== undefined) cache.delete(oldest);
    }
    const until = Math.min(now() + CACHE_MS, expiresAt !== undefined ? expiresAt * 1_000 : Infinity);
    cache.set(key, { until, principal });
    return principal;
  };
}
