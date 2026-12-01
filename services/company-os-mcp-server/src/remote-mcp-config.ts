import { timingSafeEqual } from "node:crypto";

import type { AgentAppAuthConfig } from "./agent-app-auth.js";
import { resolveConfig, type Env } from "./client.js";
import type { CustomerAgentMcpConfig } from "./customer-agent-mcp.js";
import type { PairingOAuthConfig } from "./pairing-oauth.js";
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

/**
 * The most a remote session may ever write on its own `confirm=true` instead
 * of a cited human approval: task creation, task evidence, starting and
 * steering a task's run, and state changes the host allows (owner decision,
 * 2026-10-15). Approvals, deletes, admin, policy, credentials, catalogs and
 * generic dispatch are deliberately absent; widening this list is a
 * governance change, not configuration.
 */
export const REMOTE_MCP_CONFIRMABLE_WRITE_TOOLS: ReadonlySet<string> = new Set([
  "company_os_create_task",
  "company_os_append_task_evidence",
  "company_os_execute_task",
  "company_os_steer",
  "company_os_set_task_state",
]);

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
  /** Shared operator bearer; empty when only per-person OAuth tokens are accepted. */
  inboundToken: string;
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
  /** Write tools whose own confirm=true authorizes one write (subset of REMOTE_MCP_CONFIRMABLE_WRITE_TOOLS). */
  confirmTools?: Set<string>;
  allowedHosts: string[];
  allowedOrigins: string[];
  /** Customer personal-agent endpoint; absent unless its issuer is configured. */
  customerAgent?: CustomerAgentMcpConfig;
  /** Per-person OAuth sign-in for outside agents; absent unless its issuer is configured. */
  agentAppAuth?: AgentAppAuthConfig;
  /** Pairing-code OAuth with this bridge as issuer; absent unless its state file is configured. */
  pairingOAuth?: PairingOAuthConfig;
};

/** An absolute https URL (http only for loopback) with no query, fragment, or credentials. */
function secureUrl(raw: string, label: string): URL {
  let parsed: URL;
  try {
    parsed = new URL(raw);
  } catch {
    throw new Error(`${label} must be an absolute URL`);
  }
  const loopback = ["localhost", "127.0.0.1", "[::1]"].includes(parsed.hostname);
  if (parsed.protocol !== "https:" && !(parsed.protocol === "http:" && loopback)) {
    throw new Error(`${label} must use https (http only for loopback)`);
  }
  if (parsed.search || parsed.hash || parsed.username || parsed.password) {
    throw new Error(`${label} must not carry a query, fragment, or credentials`);
  }
  return parsed;
}

/**
 * Outside-agent OAuth is opt-in: it exists only when the Console issuer and
 * this server's public URL are configured. The resource identifier is the
 * MCP endpoint's public URL, which tokens must have been issued for.
 */
function resolveAgentAppAuthConfig(env: Env, path: string): AgentAppAuthConfig | undefined {
  const issuerRaw = firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER"]);
  if (!issuerRaw) return undefined;
  const publicUrl = requiredEnv(
    firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL"]),
    "HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL (required with HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER)",
  );
  const issuer = secureUrl(issuerRaw, "HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER");
  return {
    issuer: issuer.toString().replace(/\/+$/, ""),
    resource: new URL(path, secureUrl(publicUrl, "HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL")).toString(),
    path,
    allowSharedToken: isTruthy(env.HSM_COMPANY_OS_REMOTE_MCP_ALLOW_SHARED_TOKEN),
  };
}

/**
 * Pairing-code sign-in is opt-in: it exists only when its private state file
 * and this server's public URL are configured. The bridge is then its own
 * issuer, so it cannot also defer to the Company OS agent-app issuer.
 */
function resolvePairingOAuthConfig(env: Env, path: string): PairingOAuthConfig | undefined {
  const stateFile = firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_PAIRING_STATE_FILE"]);
  if (!stateFile) return undefined;
  if (firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER"])) {
    throw new Error(
      "HSM_COMPANY_OS_REMOTE_MCP_PAIRING_STATE_FILE (pairing sign-in) and HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER cannot both be set",
    );
  }
  const publicUrl = secureUrl(
    requiredEnv(
      firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL"]),
      "HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL (required with HSM_COMPANY_OS_REMOTE_MCP_PAIRING_STATE_FILE)",
    ),
    "HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL",
  );
  return {
    issuer: publicUrl.origin,
    resource: new URL(path, publicUrl).toString(),
    path,
    stateFile,
  };
}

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

/**
 * The customer personal-agent endpoint is opt-in: it exists only when the
 * company's Console OAuth issuer and this server's public URL are configured,
 * and the issuer must name the same company this bridge is bound to.
 */
function resolveCustomerAgentConfig(
  env: Env,
  companyId: string,
  path: string,
): CustomerAgentMcpConfig | undefined {
  const issuerRaw = firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_CUSTOMER_AGENT_ISSUER"]);
  if (!issuerRaw) return undefined;
  const publicUrl = requiredEnv(
    firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL"]),
    "HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL (required with HSM_COMPANY_OS_REMOTE_MCP_CUSTOMER_AGENT_ISSUER)",
  );
  const secureUrl = (raw: string, label: string): URL => {
    let parsed: URL;
    try {
      parsed = new URL(raw);
    } catch {
      throw new Error(`${label} must be an absolute URL`);
    }
    const loopback = ["localhost", "127.0.0.1", "[::1]"].includes(parsed.hostname);
    if (parsed.protocol !== "https:" && !(parsed.protocol === "http:" && loopback)) {
      throw new Error(`${label} must use https (http only for loopback)`);
    }
    if (parsed.search || parsed.hash || parsed.username || parsed.password) {
      throw new Error(`${label} must not carry a query, fragment, or credentials`);
    }
    return parsed;
  };
  const issuer = secureUrl(issuerRaw, "HSM_COMPANY_OS_REMOTE_MCP_CUSTOMER_AGENT_ISSUER");
  const expectedIssuerPath = `/oauth/${normalizeCompanyId(companyId)}`;
  if (issuer.pathname.replace(/\/+$/, "").toLowerCase() !== expectedIssuerPath) {
    throw new Error(
      `HSM_COMPANY_OS_REMOTE_MCP_CUSTOMER_AGENT_ISSUER must be the Console issuer for this company (…${expectedIssuerPath})`,
    );
  }
  const customerPath = `${path.replace(/\/+$/, "")}/customer`;
  return {
    issuer: issuer.toString().replace(/\/+$/, ""),
    resource: new URL(customerPath, secureUrl(publicUrl, "HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL")).toString(),
    path: customerPath,
  };
}

export function resolveCompanyOsRemoteMcpConfig(env: Env = process.env): CompanyOsRemoteMcpConfig {
  const base = resolveConfig(env);
  const inboundTokenRaw = firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_TOKEN"]);
  if (!firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER"])) {
    requiredEnv(inboundTokenRaw, "HSM_COMPANY_OS_REMOTE_MCP_TOKEN");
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

  const confirmTools = new Set(
    parseList(env.HSM_COMPANY_OS_REMOTE_MCP_CONFIRM_TOOLS, "HSM_COMPANY_OS_REMOTE_MCP_CONFIRM_TOOLS"),
  );
  const notConfirmable = [...confirmTools].filter((name) => !REMOTE_MCP_CONFIRMABLE_WRITE_TOOLS.has(name));
  if (notConfirmable.length > 0) {
    throw new Error(
      `HSM_COMPANY_OS_REMOTE_MCP_CONFIRM_TOOLS may only name ${[...REMOTE_MCP_CONFIRMABLE_WRITE_TOOLS].join(", ")}: ${notConfirmable.join(", ")}`,
    );
  }
  const unscoped = [...confirmTools].filter((name) => !toolScope.has(name));
  if (unscoped.length > 0) {
    throw new Error(`HSM_COMPANY_OS_REMOTE_MCP_CONFIRM_TOOLS names tools outside the allowlist: ${unscoped.join(", ")}`);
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
  // With per-person OAuth configured, the shared operator bearer is refused
  // unless HSM_COMPANY_OS_REMOTE_MCP_ALLOW_SHARED_TOKEN=1 keeps it as a fallback.
  const agentAppAuth = resolveAgentAppAuthConfig(env, path);
  const inboundToken =
    agentAppAuth && !agentAppAuth.allowSharedToken
      ? ""
      : requiredEnv(inboundTokenRaw, "HSM_COMPANY_OS_REMOTE_MCP_TOKEN");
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
    confirmTools,
    allowedHosts,
    allowedOrigins,
    customerAgent: resolveCustomerAgentConfig(env, companyId, path),
    agentAppAuth,
    pairingOAuth: resolvePairingOAuthConfig(env, path),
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
  if (!presented || !expectedToken) return false;
  const presentedBytes = Buffer.from(presented);
  const expectedBytes = Buffer.from(expectedToken);
  if (presentedBytes.byteLength !== expectedBytes.byteLength) return false;
  return timingSafeEqual(presentedBytes, expectedBytes);
}
