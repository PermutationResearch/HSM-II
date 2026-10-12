import { timingSafeEqual } from "node:crypto";

import { resolveConfig, type Env } from "./client.js";
import { COMPANY_OS_MCP_READ_ONLY_TOOL_NAMES } from "./tool-definitions.js";
import { parseCompanyOsMcpToolScope } from "./tool-scope.js";

export const DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS = [
  "company_os_health",
  "company_os_list_companies",
  "company_os_get_company",
  "company_os_get_document_profile",
  "company_os_dashboard",
  "company_os_list_tasks",
  "company_os_get_task",
  "company_os_list_agent_runs",
  "company_os_run_story",
  "company_os_list_run_surfaces",
  "company_os_trace_query",
  "company_os_search_memory",
  "company_os_list_approvals",
  "company_os_show_approval",
  "company_os_verify_task",
  "company_os_verify_run",
] as const;

/**
 * The default remote surface is deliberately smaller than the standalone
 * Company OS catalog. Keep this set explicit: a newly-added MCP tool must not
 * become remotely callable by accident.
 */
export const DEFAULT_COMPANY_OS_REMOTE_MCP_TOOL_SCOPE = new Set<string>(
  DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS,
);

/** Tools that are safe to expose without enabling remote mutations. */
export const COMPANY_OS_REMOTE_MCP_READ_ONLY_TOOLS: ReadonlySet<string> = new Set(
  COMPANY_OS_MCP_READ_ONLY_TOOL_NAMES,
);

export type CompanyOsRemoteMcpConfig = {
  apiBase: string;
  apiBearerToken?: string;
  companyId: string;
  principalToken: string;
  principalCompanyId: string;
  actor: string;
  approvalMode: "strict" | "permissive" | "bound";
  inboundToken?: string;
  oauth?: {
    issuer: string;
    jwksUri: string;
    resource: string;
    zeronRedirectUri?: string;
  };
  host: string;
  port: number;
  path: string;
  maxBodyBytes: number;
  maxRequestsPerMinute: number;
  maxSessions: number;
  sessionIdleTtlMs: number;
  maxRateLimitKeys: number;
  toolScope: Set<string>;
  allowMutations: boolean;
  allowedHosts: string[];
  allowedOrigins: string[];
};

function firstEnv(env: Env, keys: string[]): string | undefined {
  for (const key of keys) {
    const value = env[key]?.trim();
    if (value) return value;
  }
  return undefined;
}

function requiredEnv(value: string | undefined, label: string): string {
  if (!value) throw new Error(`Company OS remote MCP configuration is missing ${label}`);
  return value;
}

function parseInteger(
  raw: string | undefined,
  fallback: number,
  label: string,
  minimum: number,
  maximum: number,
): number {
  if (raw === undefined) return fallback;
  if (!/^\d+$/.test(raw)) throw new Error(`${label} must be an integer between ${minimum} and ${maximum}`);
  const value = Number(raw);
  if (!Number.isSafeInteger(value) || value < minimum || value > maximum) {
    throw new Error(`${label} must be an integer between ${minimum} and ${maximum}`);
  }
  return value;
}

function parseList(raw: string | undefined, label: string): string[] {
  if (raw === undefined) return [];
  const values = raw.split(",").map((value) => value.trim()).filter(Boolean);
  if (values.length === 0) throw new Error(`${label} must not be empty`);
  return [...new Set(values)];
}

function isTruthy(raw: string | undefined): boolean {
  return raw === "1" || raw?.toLowerCase() === "true";
}

function normalizeCompanyId(value: string): string {
  return value.trim().toLowerCase();
}

export function httpsUrl(raw: string, label: string): URL {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw new Error(`${label} must be an absolute HTTPS URL`);
  }
  if (url.protocol !== "https:" || url.username || url.password || url.search || url.hash) {
    throw new Error(`${label} must be an absolute HTTPS URL without credentials, query, or fragment`);
  }
  return url;
}

export function resolveCompanyOsRemoteMcpConfig(env: Env = process.env): CompanyOsRemoteMcpConfig {
  const base = resolveConfig(env);
  const inboundToken = firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_TOKEN"]);
  const oauthIssuer = firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_OAUTH_ISSUER"]);
  if (Boolean(inboundToken) === Boolean(oauthIssuer)) {
    throw new Error("Company OS remote MCP requires exactly one of HSM_COMPANY_OS_REMOTE_MCP_TOKEN or HSM_COMPANY_OS_REMOTE_MCP_OAUTH_ISSUER");
  }
  const companyId = requiredEnv(base.defaultCompanyId, "HSM_COMPANY_ID");
  const principalToken = requiredEnv(base.principalToken, "HSM_COMPANY_PRINCIPAL_TOKEN");
  const principalCompanyId = requiredEnv(
    base.principalCompanyId,
    "HSM_COMPANY_PRINCIPAL_COMPANY_ID",
  );
  if (normalizeCompanyId(companyId) !== normalizeCompanyId(principalCompanyId)) {
    throw new Error(
      "Company OS remote MCP configuration requires HSM_COMPANY_ID and the principal company binding to match",
    );
  }

  const remoteScopeRaw = env.HSM_COMPANY_OS_REMOTE_MCP_TOOLS?.trim();
  const toolScope =
    remoteScopeRaw === undefined
      ? new Set(DEFAULT_COMPANY_OS_REMOTE_MCP_TOOL_SCOPE)
      : parseCompanyOsMcpToolScope(remoteScopeRaw)!;
  const allowMutations = isTruthy(env.HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS);
  const nonReadOnly = [...toolScope].filter((name) => !COMPANY_OS_REMOTE_MCP_READ_ONLY_TOOLS.has(name));
  if (nonReadOnly.length > 0 && !allowMutations) {
    throw new Error(
      `Remote MCP mutation tools require HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS=1: ${nonReadOnly.join(", ")}`,
    );
  }

  const host = firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_HOST"]) ?? "127.0.0.1";
  const port = parseInteger(
    firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_PORT"]),
    3850,
    "HSM_COMPANY_OS_REMOTE_MCP_PORT",
    0,
    65_535,
  );
  const path = firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_PATH"]) ?? "/mcp";
  if (!path.startsWith("/") || path.includes("?") || path.includes("#") || path.length > 256) {
    throw new Error("HSM_COMPANY_OS_REMOTE_MCP_PATH must be an absolute path without query or fragment");
  }
  let oauth: CompanyOsRemoteMcpConfig["oauth"];
  if (oauthIssuer) {
    httpsUrl(oauthIssuer, "HSM_COMPANY_OS_REMOTE_MCP_OAUTH_ISSUER");
    const jwksUri = httpsUrl(requiredEnv(firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_OAUTH_JWKS_URI"]),
      "HSM_COMPANY_OS_REMOTE_MCP_OAUTH_JWKS_URI"), "HSM_COMPANY_OS_REMOTE_MCP_OAUTH_JWKS_URI");
    const resource = httpsUrl(requiredEnv(firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_RESOURCE"]),
      "HSM_COMPANY_OS_REMOTE_MCP_RESOURCE"), "HSM_COMPANY_OS_REMOTE_MCP_RESOURCE");
    if (resource.pathname !== path) {
      throw new Error("HSM_COMPANY_OS_REMOTE_MCP_RESOURCE path must match HSM_COMPANY_OS_REMOTE_MCP_PATH");
    }
    const zeronRedirectUri = firstEnv(env, ["HSM_COMPANY_OS_ZERON_OAUTH_REDIRECT_URI"]);
    if (zeronRedirectUri) {
      let redirect: URL;
      try { redirect = new URL(zeronRedirectUri); }
      catch { throw new Error("HSM_COMPANY_OS_ZERON_OAUTH_REDIRECT_URI must be an absolute URL"); }
      if (redirect.hash || redirect.username || redirect.password ||
          !((redirect.protocol === "http:" && ["127.0.0.1", "[::1]", "localhost"].includes(redirect.hostname)) ||
            (redirect.protocol === "https:" && redirect.hostname === resource.hostname))) {
        throw new Error("HSM_COMPANY_OS_ZERON_OAUTH_REDIRECT_URI must be a loopback HTTP or same-host HTTPS URL");
      }
    }
    oauth = { issuer: oauthIssuer, jwksUri: jwksUri.href, resource: resource.href, zeronRedirectUri };
  }
  const allowedHosts = parseList(env.HSM_COMPANY_OS_REMOTE_MCP_ALLOWED_HOSTS, "HSM_COMPANY_OS_REMOTE_MCP_ALLOWED_HOSTS");
  const allowedOrigins = parseList(
    env.HSM_COMPANY_OS_REMOTE_MCP_ALLOWED_ORIGINS,
    "HSM_COMPANY_OS_REMOTE_MCP_ALLOWED_ORIGINS",
  );

  return {
    apiBase: base.apiBase,
    apiBearerToken: base.bearerToken,
    companyId,
    principalToken,
    principalCompanyId,
    actor: base.actor,
    // The local stdio client may opt into permissive automation, but a remote
    // provider boundary is never allowed to inherit that mutation behavior. It
    // is `bound`, not merely `strict`: a remote model's confirm=true is not a
    // human decision, so every mutation must cite a human-decided approval.
    approvalMode: "bound",
    inboundToken,
    oauth,
    host,
    port,
    path,
    maxBodyBytes: parseInteger(
      firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_MAX_BODY_BYTES"]),
      1_048_576,
      "HSM_COMPANY_OS_REMOTE_MCP_MAX_BODY_BYTES",
      16_384,
      8 * 1024 * 1024,
    ),
    maxRequestsPerMinute: parseInteger(
      firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_MAX_REQUESTS_PER_MINUTE"]),
      120,
      "HSM_COMPANY_OS_REMOTE_MCP_MAX_REQUESTS_PER_MINUTE",
      1,
      100_000,
    ),
    maxSessions: parseInteger(
      firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_MAX_SESSIONS"]),
      256,
      "HSM_COMPANY_OS_REMOTE_MCP_MAX_SESSIONS",
      1,
      10_000,
    ),
    sessionIdleTtlMs: parseInteger(
      firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_SESSION_IDLE_TTL_MS"]),
      30 * 60_000,
      "HSM_COMPANY_OS_REMOTE_MCP_SESSION_IDLE_TTL_MS",
      60_000,
      24 * 60 * 60_000,
    ),
    maxRateLimitKeys: parseInteger(
      firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_MAX_RATE_LIMIT_KEYS"]),
      4_096,
      "HSM_COMPANY_OS_REMOTE_MCP_MAX_RATE_LIMIT_KEYS",
      1,
      100_000,
    ),
    toolScope,
    allowMutations,
    allowedHosts,
    allowedOrigins,
  };
}

export function extractBearerToken(authorization: string | undefined): string | undefined {
  const match = /^Bearer ([^\s]+)$/i.exec(authorization?.trim() ?? "");
  return match?.[1];
}

export function hasValidRemoteMcpBearer(
  authorization: string | undefined,
  expectedToken: string,
): boolean {
  const presented = extractBearerToken(authorization);
  if (!presented) return false;
  const presentedBytes = Buffer.from(presented);
  const expectedBytes = Buffer.from(expectedToken);
  if (presentedBytes.byteLength !== expectedBytes.byteLength) return false;
  return timingSafeEqual(presentedBytes, expectedBytes);
}
