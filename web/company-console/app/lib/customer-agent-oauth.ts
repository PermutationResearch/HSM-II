/**
 * Customer personal-agent OAuth: pure helpers shared by the Console's public
 * discovery documents, OAuth endpoints, consent pages, and resource proxy.
 *
 * Each company is its own issuer (`<origin>/oauth/<companyId>`) so an agent
 * discovers one company's authorization server per RFC 8414 path insertion,
 * and the protected resource (`<origin>/api/customer-agent/<companyId>`)
 * points back at it per RFC 9728. Only public PKCE clients are supported.
 */

import { isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

export const CUSTOMER_AGENT_SCOPES = ["customer:requests.read"] as const;

const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const INVITE_CODE = /^hsmci_[0-9a-f]{64}$/;
const MAX_PARAM_LENGTH = 2048;

export function normalizeCompanyIdParam(raw: string | undefined | null): string | null {
  const value = (raw ?? "").trim();
  return COMPANY_ID.test(value) ? value.toLowerCase() : null;
}

export function isInviteCode(value: JsonValue | undefined): value is string {
  return isStringValue(value) && INVITE_CODE.test(value);
}

/**
 * The issuer must not move with whatever Host header a request carries, so the
 * configured public Console origin wins; the request (or page) origin is the
 * local-development fallback. The default reads the variable literally so
 * Next inlines it into client bundles and invite links match the issuer.
 */
export function issuerOrigin(
  fallbackOrigin: string,
  configured: string | undefined = process.env.NEXT_PUBLIC_COMPANY_CONSOLE_ORIGIN,
): string {
  return ((configured ?? "").trim() || fallbackOrigin).replace(/\/+$/, "");
}

export function issuerUrl(origin: string, companyId: string): string {
  return `${origin}/oauth/${companyId}`;
}

export function resourceUrl(origin: string, companyId: string): string {
  return `${origin}/api/customer-agent/${companyId}`;
}

export function protectedResourceMetadataUrl(origin: string, companyId: string): string {
  return `${origin}/.well-known/oauth-protected-resource/api/customer-agent/${companyId}`;
}

/** RFC 8414 authorization server metadata. */
export function authorizationServerMetadata(origin: string, companyId: string) {
  return {
    issuer: issuerUrl(origin, companyId),
    authorization_endpoint: `${origin}/oauth/${companyId}/authorize`,
    token_endpoint: `${origin}/api/oauth/${companyId}/token`,
    revocation_endpoint: `${origin}/api/oauth/${companyId}/revoke`,
    response_types_supported: ["code"],
    grant_types_supported: ["authorization_code", "refresh_token"],
    code_challenge_methods_supported: ["S256"],
    token_endpoint_auth_methods_supported: ["none"],
    revocation_endpoint_auth_methods_supported: ["none"],
    scopes_supported: [...CUSTOMER_AGENT_SCOPES],
  };
}

/** RFC 9728 protected resource metadata. */
export function protectedResourceMetadata(origin: string, companyId: string) {
  return {
    resource: resourceUrl(origin, companyId),
    authorization_servers: [issuerUrl(origin, companyId)],
    scopes_supported: [...CUSTOMER_AGENT_SCOPES],
    bearer_methods_supported: ["header"],
    resource_name: "Company OS customer request status",
  };
}

/** RFC 6750 §3 challenge, pointing agents at the RFC 9728 metadata. */
export function wwwAuthenticate(
  origin: string,
  companyId: string,
  error?: "invalid_token" | "insufficient_scope",
): string {
  const parts = [`resource_metadata="${protectedResourceMetadataUrl(origin, companyId)}"`];
  if (error) parts.push(`error="${error}"`);
  if (error === "insufficient_scope") parts.push(`scope="${CUSTOMER_AGENT_SCOPES.join(" ")}"`);
  return `Bearer ${parts.join(", ")}`;
}

export function bearerToken(authorization: string | null): string | null {
  const match = /^Bearer[ \t]+(\S+)\s*$/i.exec(authorization ?? "");
  return match ? match[1] : null;
}

export type OAuthParams = URLSearchParams | JsonObject;

function param(params: OAuthParams, name: string): string | undefined {
  const raw = params instanceof URLSearchParams ? params.get(name) : params[name];
  if (!isStringValue(raw)) return undefined;
  const value = raw.trim();
  return value && value.length <= MAX_PARAM_LENGTH ? value : undefined;
}

export type TokenRequest = {
  grantType: string;
  clientId: string;
  code?: string;
  codeVerifier?: string;
  redirectUri?: string;
  refreshToken?: string;
};

/** Token endpoint form (RFC 6749 §4.1.3, §6) → the host's camelCase body. */
export function tokenRequestFromParams(
  params: OAuthParams,
): { ok: true; body: TokenRequest } | { ok: false; error: string } {
  const grantType = param(params, "grant_type");
  const clientId = param(params, "client_id");
  if (!grantType || !clientId) return { ok: false, error: "invalid_request" };
  if (grantType !== "authorization_code" && grantType !== "refresh_token") {
    return { ok: false, error: "unsupported_grant_type" };
  }
  const body: TokenRequest = { grantType, clientId };
  for (const [field, name] of [
    ["code", "code"],
    ["codeVerifier", "code_verifier"],
    ["redirectUri", "redirect_uri"],
    ["refreshToken", "refresh_token"],
  ] as const) {
    const value = param(params, name);
    if (value) body[field] = value;
  }
  return { ok: true, body };
}

export function revokeRequestFromParams(
  params: OAuthParams,
): { token: string; clientId: string } | null {
  const token = param(params, "token");
  const clientId = param(params, "client_id");
  return token && clientId ? { token, clientId } : null;
}

export type AuthorizeRequest = {
  clientId: string;
  redirectUri: string;
  scope: string;
  state?: string;
  codeChallenge: string;
  codeChallengeMethod: "S256";
};

/**
 * Parse the agent's authorization request. A failure here is shown on the
 * consent page; nothing is ever redirected before the host has confirmed the
 * client and its exact redirect URI.
 */
export function authorizeRequestFromSearch(
  params: URLSearchParams,
): { ok: true; value: AuthorizeRequest } | { ok: false; error: string } {
  const clientId = param(params, "client_id");
  const redirectUri = param(params, "redirect_uri");
  if (!clientId || !redirectUri) {
    return { ok: false, error: "This link is missing the agent's client_id or redirect_uri." };
  }
  if (param(params, "response_type") !== "code") {
    return { ok: false, error: "Only response_type=code is supported." };
  }
  const codeChallenge = param(params, "code_challenge");
  if (!codeChallenge || param(params, "code_challenge_method") !== "S256") {
    return { ok: false, error: "The agent must use PKCE with code_challenge_method=S256." };
  }
  return {
    ok: true,
    value: {
      clientId,
      redirectUri,
      scope: param(params, "scope") ?? CUSTOMER_AGENT_SCOPES.join(" "),
      state: param(params, "state"),
      codeChallenge,
      codeChallengeMethod: "S256",
    },
  };
}

/** Only call after the host confirmed `redirectUri` is registered for the client. */
export function redirectWithError(redirectUri: string, error: string, state?: string): string {
  const url = new URL(redirectUri);
  url.searchParams.set("error", error);
  if (state) url.searchParams.set("state", state);
  return url.toString();
}

export function inviteCodeFromFragment(hash: string): string | null {
  const code = new URLSearchParams(hash.replace(/^#/, "")).get("code");
  return isInviteCode(code) ? code : null;
}

export function inviteCookieName(companyId: string): string {
  return `hsm_customer_invite_${companyId.replaceAll("-", "")}`;
}

export function inviteLink(origin: string, companyId: string, code: string): string {
  return `${origin}/oauth/${companyId}/invite#code=${code}`;
}
