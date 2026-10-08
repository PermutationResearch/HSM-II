/**
 * Outside-agent ("agent app") OAuth: pure helpers for the Console's
 * authorization server (MCP authorization 2026-07-28).
 *
 * The Console origin is the issuer. Clients are identified by a Client ID
 * Metadata Document URL; an owner/admin approves the chosen scopes on a
 * device-signed consent, and the Rust host issues an isolated `agent-app-*`
 * session bound to the client, its redirect URI and one resource.
 */

import { isStringValue, type JsonObject } from "@/app/lib/json-value";
import type { OAuthParams } from "@/app/lib/customer-agent-oauth";

export const AGENT_APP_SCOPES = [
  "company_os:connectors",
  "company_os:customers",
  "company_os:memory",
  "company_os:tasks",
  "company_os:tools",
  "company_os:validation",
  "company_os:workspace_files",
] as const;

export type AgentAppScope = (typeof AGENT_APP_SCOPES)[number];

export const AGENT_APP_SCOPE_LABELS = {
  "company_os:connectors": "Use the company's connected apps",
  "company_os:customers": "Read and update customers and their requests",
  "company_os:memory": "Read and add to company memory",
  "company_os:tasks": "Read, create and update tasks",
  "company_os:tools": "Run Company OS tools",
  "company_os:validation": "Run validation checks",
  "company_os:workspace_files": "Read and write workspace files",
} satisfies Record<AgentAppScope, string>;

const MAX_PARAM_LENGTH = 2048;
const LOOPBACK_HOSTS = new Set(["127.0.0.1", "localhost", "[::1]"]);

export function isAgentAppScope(value: string): value is AgentAppScope {
  return AGENT_APP_SCOPES.some((scope) => scope === value);
}

/** Trimmed, deduplicated and sorted, exactly as the host signs and stores them. */
export function normalizeAgentAppScopes(scopes: readonly string[]): AgentAppScope[] {
  return [...new Set(scopes.map((scope) => scope.trim()).filter(isAgentAppScope))].sort();
}

/** RFC 8414 metadata for the Console issuer. */
export function agentAppAuthorizationServerMetadata(origin: string) {
  return {
    issuer: origin,
    authorization_endpoint: `${origin}/agent-oauth/authorize`,
    token_endpoint: `${origin}/api/agent-oauth/token`,
    revocation_endpoint: `${origin}/api/agent-oauth/revoke`,
    response_types_supported: ["code"],
    grant_types_supported: ["authorization_code", "refresh_token"],
    code_challenge_methods_supported: ["S256"],
    token_endpoint_auth_methods_supported: ["none"],
    revocation_endpoint_auth_methods_supported: ["none"],
    client_id_metadata_document_supported: true,
    authorization_response_iss_parameter_supported: true,
    scopes_supported: [...AGENT_APP_SCOPES],
  };
}

/** A Client ID Metadata Document URL: https, a host, a path, no userinfo/fragment/dot segments. */
export function isClientIdUrl(raw: string): boolean {
  if (!raw.startsWith("https://") || raw.length > 512 || /\s|#/.test(raw)) return false;
  const rest = raw.slice("https://".length);
  const slash = rest.indexOf("/");
  if (slash <= 0) return false;
  const authority = rest.slice(0, slash);
  if (authority.includes("@")) return false;
  const path = rest.slice(slash).split("?", 1)[0];
  if (path.split("/").some((segment) => segment === "." || segment === "..")) return false;
  try {
    return Boolean(new URL(raw).hostname);
  } catch {
    return false;
  }
}

/** https, or http on a loopback host; no fragment or userinfo. */
export function isHttpsOrLoopback(raw: string): boolean {
  if (!raw || raw.length > MAX_PARAM_LENGTH || /\s|#/.test(raw)) return false;
  try {
    const url = new URL(raw);
    if (url.username || url.password) return false;
    if (url.protocol === "https:") return true;
    return url.protocol === "http:" && LOOPBACK_HOSTS.has(url.hostname);
  } catch {
    return false;
  }
}

export type AuthorizeRequest = {
  clientId: string;
  redirectUri: string;
  state?: string;
  codeChallenge: string;
  resource: string;
  requestedScopes: AgentAppScope[];
};

function value(params: URLSearchParams, name: string): string | undefined {
  const raw = params.get(name)?.trim();
  return raw && raw.length <= MAX_PARAM_LENGTH ? raw : undefined;
}

/**
 * Validate an RFC 6749 §4.1.1 authorization request. `redirectable` says
 * whether errors may be sent back to the client's redirect URI (only once
 * client_id and redirect_uri themselves are well formed).
 */
export function parseAuthorizeRequest(
  params: URLSearchParams,
): { ok: true; request: AuthorizeRequest } | { ok: false; error: string; description: string; redirectable: boolean } {
  const clientId = value(params, "client_id");
  const redirectUri = value(params, "redirect_uri");
  if (!clientId || !isClientIdUrl(clientId)) {
    return { ok: false, error: "invalid_client", description: "client_id must be the client's metadata document URL", redirectable: false };
  }
  if (!redirectUri || !isHttpsOrLoopback(redirectUri)) {
    return { ok: false, error: "invalid_request", description: "redirect_uri must be https or loopback http", redirectable: false };
  }
  const state = value(params, "state");
  if (value(params, "response_type") !== "code") {
    return { ok: false, error: "unsupported_response_type", description: "response_type must be code", redirectable: true };
  }
  const codeChallenge = value(params, "code_challenge");
  if (value(params, "code_challenge_method") !== "S256" || !codeChallenge || !/^[A-Za-z0-9_-]{43}$/.test(codeChallenge)) {
    return { ok: false, error: "invalid_request", description: "PKCE with code_challenge_method S256 is required", redirectable: true };
  }
  const resource = value(params, "resource");
  if (!resource || !isHttpsOrLoopback(resource)) {
    return { ok: false, error: "invalid_target", description: "resource must name the MCP server", redirectable: true };
  }
  const scopeParam = value(params, "scope");
  const requested = scopeParam ? scopeParam.split(" ").filter(Boolean) : [...AGENT_APP_SCOPES];
  const requestedScopes = normalizeAgentAppScopes(requested);
  if (requestedScopes.length === 0) {
    return { ok: false, error: "invalid_scope", description: "No requested scope is available to agent apps", redirectable: true };
  }
  return { ok: true, request: { clientId, redirectUri, state, codeChallenge, resource, requestedScopes } };
}

/** RFC 6749 §4.1.2 response (plus RFC 9207 `iss`) appended to the redirect URI. */
export function authorizationRedirect(
  redirectUri: string,
  issuer: string,
  fields: { code?: string; error?: string; error_description?: string; state?: string },
): string {
  const url = new URL(redirectUri);
  for (const [key, entry] of Object.entries(fields)) {
    if (entry) url.searchParams.set(key, entry);
  }
  url.searchParams.set("iss", issuer);
  return url.toString();
}

export function isLoopbackRedirect(redirectUri: string): boolean {
  try {
    return LOOPBACK_HOSTS.has(new URL(redirectUri).hostname);
  } catch {
    return false;
  }
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export type ApproveRequest = {
  companyId: string;
  idempotencyKey: string;
  clientId: string;
  redirectUri: string;
  resource: string;
  scopes: AgentAppScope[];
  codeChallenge: string;
  state?: string;
};

function stringField(body: JsonObject, name: string, valid: (value: string) => boolean): string | undefined {
  const raw = body[name];
  return isStringValue(raw) && valid(raw) ? raw : undefined;
}

/**
 * The consent page's approve body. Every requested scope must be an agent-app
 * scope: an unknown one is refused rather than silently dropped, so the person
 * never approves less than the page showed without knowing.
 */
export function parseApproveBody(body: JsonObject): ApproveRequest | null {
  const companyId = stringField(body, "company_id", (value) => UUID.test(value));
  const idempotencyKey = stringField(body, "idempotency_key", (value) => UUID.test(value));
  const clientId = stringField(body, "client_id", isClientIdUrl);
  const redirectUri = stringField(body, "redirect_uri", isHttpsOrLoopback);
  const resource = stringField(body, "resource", isHttpsOrLoopback);
  const codeChallenge = stringField(body, "code_challenge", (value) => /^[A-Za-z0-9_-]{43}$/.test(value));
  if (!companyId || !idempotencyKey || !clientId || !redirectUri || !resource || !codeChallenge) return null;
  const state = body.state;
  if (state !== undefined && (!isStringValue(state) || state.length > MAX_PARAM_LENGTH)) return null;
  const requested = Array.isArray(body.scopes) ? body.scopes.filter(isStringValue).map((scope) => scope.trim()) : [];
  const scopes = normalizeAgentAppScopes(requested);
  if (scopes.length === 0 || scopes.length !== new Set(requested).size) return null;
  return { companyId, idempotencyKey, clientId, redirectUri, resource, scopes, codeChallenge, state };
}

function param(params: OAuthParams, name: string): string | undefined {
  const raw = params instanceof URLSearchParams ? params.get(name) : params[name];
  if (!isStringValue(raw)) return undefined;
  const trimmed = raw.trim();
  return trimmed && trimmed.length <= MAX_PARAM_LENGTH ? trimmed : undefined;
}

/** Token endpoint form (RFC 6749 §4.1.3, §6) → the host's body (same field names). */
export function agentAppTokenBody(
  params: OAuthParams,
): { ok: true; body: JsonObject } | { ok: false; error: string } {
  const grantType = param(params, "grant_type");
  const clientId = param(params, "client_id");
  if (!grantType || !clientId) return { ok: false, error: "invalid_request" };
  if (grantType !== "authorization_code" && grantType !== "refresh_token") {
    return { ok: false, error: "unsupported_grant_type" };
  }
  const body: JsonObject = { grant_type: grantType, client_id: clientId };
  for (const name of ["code", "code_verifier", "redirect_uri", "resource", "refresh_token"]) {
    const entry = param(params, name);
    if (entry) body[name] = entry;
  }
  return { ok: true, body };
}

export function agentAppRevokeBody(params: OAuthParams): JsonObject | null {
  const token = param(params, "token");
  const clientId = param(params, "client_id");
  return token && clientId ? { token, client_id: clientId } : null;
}
