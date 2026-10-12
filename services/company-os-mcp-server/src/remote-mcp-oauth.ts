import { createRemoteJWKSet, jwtVerify, type JWTVerifyGetKey } from "jose";

import { extractBearerToken, type CompanyOsRemoteMcpConfig } from "./remote-mcp-config.js";

export const MCP_READ_SCOPE = "company_os:mcp:read";
export const MCP_WRITE_SCOPE = "company_os:mcp:write";

export type RemoteMcpOAuthIdentity = {
  /** Stable across token refreshes, but distinct for each OAuth client. */
  sessionPrincipal: string;
  scopes: ReadonlySet<string>;
};

export function createRemoteMcpOAuthVerifier(
  config: CompanyOsRemoteMcpConfig,
  keyResolver?: JWTVerifyGetKey,
) {
  if (!config.oauth) throw new Error("OAuth configuration is required");
  const { issuer, jwksUri, resource } = config.oauth;
  const keys = keyResolver ?? createRemoteJWKSet(new URL(jwksUri), {
    timeoutDuration: 5_000,
    cooldownDuration: 30_000,
  });
  return async (authorization: string | undefined): Promise<RemoteMcpOAuthIdentity | undefined> => {
    const token = extractBearerToken(authorization);
    if (!token) return undefined;
    try {
      const { payload } = await jwtVerify(token, keys, {
        issuer,
        audience: resource,
        algorithms: ["RS256", "ES256", "EdDSA"],
      });
      if (typeof payload.exp !== "number" || !Number.isInteger(payload.exp) ||
          typeof payload.sub !== "string" || !payload.sub ||
          typeof payload.client_id !== "string" || !payload.client_id ||
          typeof payload.company_id !== "string" ||
          payload.company_id.toLowerCase() !== config.companyId.toLowerCase() ||
          typeof payload.scope !== "string") return undefined;
      const scopes = new Set(payload.scope.split(/\s+/).filter(Boolean));
      if (!scopes.has(MCP_READ_SCOPE)) return undefined;
      return {
        sessionPrincipal: `${issuer}\u0000${payload.sub}\u0000${payload.client_id}`,
        scopes,
      };
    } catch {
      return undefined;
    }
  };
}

export function remoteMcpResourceMetadata(config: CompanyOsRemoteMcpConfig): Record<string, unknown> {
  if (!config.oauth) throw new Error("OAuth configuration is required");
  return {
    resource: config.oauth.resource,
    authorization_servers: [config.oauth.issuer],
    bearer_methods_supported: ["header"],
    scopes_supported: [MCP_READ_SCOPE, MCP_WRITE_SCOPE],
  };
}

export function remoteMcpZeronClientMetadata(config: CompanyOsRemoteMcpConfig): Record<string, unknown> | undefined {
  const oauth = config.oauth;
  if (!oauth?.zeronRedirectUri) return undefined;
  const resource = new URL(oauth.resource);
  const clientId = new URL("/oauth/zeron-company-os.json", resource.origin).href;
  return {
    client_id: clientId,
    client_name: "Zeron Company OS Desktop",
    client_uri: resource.origin,
    redirect_uris: [oauth.zeronRedirectUri],
    grant_types: ["authorization_code"],
    response_types: ["code"],
    token_endpoint_auth_method: "none",
  };
}
