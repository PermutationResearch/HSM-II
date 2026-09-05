import { timingSafeEqual } from "node:crypto";

import { resolveConfig, type Env } from "./client.js";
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
export const COMPANY_OS_REMOTE_MCP_READ_ONLY_TOOLS = new Set<string>([
  ...DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS,
  "company_os_quality_pack",
  "company_os_quality_context",
  "company_os_quality_promotion_preview",
  "company_os_private_corpus_search",
  "company_os_operator_vocabulary",
  "company_os_operator_utilities",
  "company_os_operator_utility",
  "company_os_mcp_connectors",
  "company_os_mcp_connector",
  "company_os_mcp_resources",
  "company_os_mcp_prompts",
  "company_os_list_task_events",
  "company_os_list_approvals",
  "company_os_show_approval",
  "company_os_list_receipts",
  "company_os_show_receipt",
  "company_os_verify_receipt",
  "company_os_list_agent_runs",
  "company_os_ps",
  "company_os_get_agent_run",
  "company_os_run_story",
  "company_os_inspect",
  "company_os_what",
  "company_os_why",
  "company_os_workflow_frame_timeline",
  "company_os_timeline",
  "company_os_workflow_frame_diff",
  "company_os_diff",
  "company_os_workflow_frame_operation_preview",
  "company_os_preview",
  "company_os_rewind",
  "company_os_replay",
  "company_os_projection_health",
  "company_os_list_beads_projection_proofs",
  "company_os_list_beads_outbox",
  "company_os_get_beads_outbox_operation",
  "company_os_list_recovery_executions",
  "company_os_discover_tools",
  "company_os_describe_tool",
  "company_os_hitl_should_pause",
  "company_os_hitl_preferences",
  "company_passport_get",
  "company_passport_industry_packs",
]);

export type CompanyOsRemoteMcpConfig = {
  apiBase: string;
  apiBearerToken?: string;
  companyId: string;
  principalToken: string;
  principalCompanyId: string;
  actor: string;
  approvalMode: "strict" | "permissive";
  inboundToken: string;
  host: string;
  port: number;
  path: string;
  maxBodyBytes: number;
  maxRequestsPerMinute: number;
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

export function resolveCompanyOsRemoteMcpConfig(env: Env = process.env): CompanyOsRemoteMcpConfig {
  const base = resolveConfig(env);
  const inboundToken = requiredEnv(
    firstEnv(env, ["HSM_COMPANY_OS_REMOTE_MCP_TOKEN"]),
    "HSM_COMPANY_OS_REMOTE_MCP_TOKEN",
  );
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
    // provider boundary is never allowed to inherit that mutation behavior.
    approvalMode: "strict",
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
