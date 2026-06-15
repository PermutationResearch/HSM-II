export type JsonValue =
  | string
  | number
  | boolean
  | null
  | JsonValue[]
  | { [key: string]: JsonValue };

export type JsonObject = { [key: string]: JsonValue };

export type Env = Record<string, string | undefined>;

export type ApprovalMode = "strict" | "permissive";

export type CompanyOsMcpConfig = {
  apiBase: string;
  bearerToken?: string;
  defaultCompanyId?: string;
  actor: string;
  approvalMode: ApprovalMode;
};

export type ClientOptions = Partial<CompanyOsMcpConfig> & {
  fetchImpl?: typeof fetch;
  timeoutMs?: number;
};

export type RequestOptions = {
  query?: Record<string, unknown>;
  body?: unknown;
  headers?: Record<string, string>;
};

const MAX_RESPONSE_BODY_BYTES = Math.max(
  1024,
  Number.parseInt(process.env["HSM_COMPANY_MCP_MAX_RESPONSE_BODY_BYTES"] ?? "1048576", 10) || 1_048_576,
);

export class CompanyOsMcpApiError extends Error {
  readonly status: number;
  readonly body: unknown;

  constructor(status: number, message: string, body: unknown) {
    super(`Company OS API error ${status}: ${message}`);
    this.name = "CompanyOsMcpApiError";
    this.status = status;
    this.body = body;
  }
}

export class ApprovalRequiredError extends Error {
  constructor(action: string) {
    super(`Approval confirmation required before ${action}. Set confirm=true after operator approval.`);
    this.name = "ApprovalRequiredError";
  }
}

function firstEnv(env: Env, keys: string[]): string | undefined {
  for (const key of keys) {
    const value = env[key]?.trim();
    if (value) return value;
  }
  return undefined;
}

async function responseTextLimited(res: Response, maxBytes = MAX_RESPONSE_BODY_BYTES): Promise<string> {
  if (!res.body) return "";
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let text = "";
  let bytes = 0;
  while (bytes < maxBytes) {
    const { done, value } = await reader.read();
    if (done) break;
    const take = value.subarray(0, Math.max(0, maxBytes - bytes));
    bytes += take.byteLength;
    text += decoder.decode(take, { stream: bytes < maxBytes });
    if (take.byteLength < value.byteLength) {
      text += "\n[truncated]";
      await reader.cancel().catch(() => {});
      break;
    }
  }
  return text + decoder.decode();
}

function parseJsonResponse(text: string): unknown {
  if (!text) return "";
  try {
    return JSON.parse(text);
  } catch {
    return { error: "response body was not valid JSON", body: text };
  }
}

export function resolveConfig(env: Env = process.env): CompanyOsMcpConfig {
  const approvalMode = firstEnv(env, ["HSM_COMPANY_MCP_APPROVAL_MODE", "COMPANY_OS_MCP_APPROVAL_MODE"]);
  return {
    apiBase: (
      firstEnv(env, [
        "HSM_COMPANY_API_BASE",
        "HSM_COMPANY_API_URL",
        "HSM_API_URL",
        "HSM_HYPERGRAPH_URL",
      ]) ?? "http://127.0.0.1:3847"
    ).replace(/\/+$/, ""),
    bearerToken: firstEnv(env, ["HSM_COMPANY_API_BEARER", "HSM_COMPANY_API_TOKEN", "COMPANY_OS_API_TOKEN"]),
    defaultCompanyId: firstEnv(env, ["HSM_COMPANY_ID", "COMPANY_OS_COMPANY_ID"]),
    actor: firstEnv(env, ["OUROBOROS_ACTOR_ID", "HSM_COMPANY_TASK_ACTOR", "COMPANY_OS_ACTOR"]) ?? "mcp",
    approvalMode: approvalMode === "permissive" ? "permissive" : "strict",
  };
}

export class CompanyOsMcpClient {
  readonly apiBase: string;
  readonly bearerToken?: string;
  readonly defaultCompanyId?: string;
  readonly actor: string;
  readonly approvalMode: ApprovalMode;

  private readonly fetchImpl: typeof fetch;
  private readonly timeoutMs: number;

  constructor(options: ClientOptions = {}) {
    const envConfig = resolveConfig();
    this.apiBase = (options.apiBase ?? envConfig.apiBase).replace(/\/+$/, "");
    this.bearerToken = options.bearerToken ?? envConfig.bearerToken;
    this.defaultCompanyId = options.defaultCompanyId ?? envConfig.defaultCompanyId;
    this.actor = options.actor ?? envConfig.actor;
    this.approvalMode = options.approvalMode ?? envConfig.approvalMode;
    this.fetchImpl = options.fetchImpl ?? fetch;
    this.timeoutMs = options.timeoutMs ?? 120_000;
  }

  requireCompanyId(companyId?: string): string {
    const resolved = companyId?.trim() || this.defaultCompanyId;
    if (!resolved) {
      throw new Error("company_id is required. Pass company_id or set HSM_COMPANY_ID.");
    }
    return resolved;
  }

  async get<T = unknown>(path: string, options: RequestOptions = {}): Promise<T> {
    return this.request<T>("GET", path, options);
  }

  async post<T = unknown>(path: string, body?: unknown, options: Omit<RequestOptions, "body"> = {}): Promise<T> {
    return this.request<T>("POST", path, { ...options, body });
  }

  async patch<T = unknown>(path: string, body?: unknown, options: Omit<RequestOptions, "body"> = {}): Promise<T> {
    return this.request<T>("PATCH", path, { ...options, body });
  }

  async request<T = unknown>(method: string, path: string, options: RequestOptions = {}): Promise<T> {
    const url = this.url(path, options.query);
    const headers: Record<string, string> = { Accept: "application/json", ...(options.headers ?? {}) };
    if (this.bearerToken) headers.Authorization = `Bearer ${this.bearerToken}`;
    const init: RequestInit = {
      method,
      headers,
      signal: AbortSignal.timeout(this.timeoutMs),
    };
    if (options.body !== undefined) {
      headers["Content-Type"] = "application/json";
      init.body = JSON.stringify(options.body);
    }

    const res = await this.fetchImpl(url, init);
    const contentType = res.headers.get("content-type") ?? "";
    const text = await responseTextLimited(res);
    const parsed = contentType.includes("application/json") ? parseJsonResponse(text) : text;
    if (!res.ok) {
      const message =
        typeof parsed === "object" && parsed !== null && "error" in parsed
          ? String((parsed as { error?: unknown }).error)
          : res.statusText;
      throw new CompanyOsMcpApiError(res.status, message, parsed);
    }
    return parsed as T;
  }

  private url(path: string, query?: Record<string, unknown>): string {
    const url = new URL(path.startsWith("/") ? `${this.apiBase}${path}` : `${this.apiBase}/${path}`);
    for (const [key, value] of Object.entries(query ?? {})) {
      if (value === undefined || value === null || value === "") continue;
      url.searchParams.set(key, String(value));
    }
    return url.toString();
  }
}

type WithCompany = { company_id?: string };
type WithConfirm = { confirm?: boolean };

function encode(value: string): string {
  return encodeURIComponent(value);
}

function requireConfirmation(client: CompanyOsMcpClient, action: string, params: WithConfirm): void {
  if (client.approvalMode === "strict" && params.confirm !== true) {
    throw new ApprovalRequiredError(action);
  }
}

export function createCompanyOsToolHandlers(client = new CompanyOsMcpClient()) {
  return {
    company_os_health: () => client.get("/api/company/health"),

    company_os_list_companies: () => client.get("/api/company/companies"),

    company_os_get_company: (params: WithCompany) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}`);
    },

    company_os_dashboard: (params: WithCompany) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/dashboard`);
    },

    company_os_list_tasks: (params: WithCompany & { state?: string; agent?: string; limit?: number }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/tasks`, {
        query: { state: params.state, agent: params.agent, limit: params.limit },
      });
    },

    company_os_list_task_events: (params: { task_id: string }) =>
      client.get(`/api/company/tasks/${encode(params.task_id)}/events`),

    company_os_record_task_decision: (
      params: WithConfirm & {
        task_id: string;
        decision_mode: "auto" | "admin_required" | "blocked";
        reason?: string;
        actor?: string;
        idempotency_key?: string;
      },
    ) => {
      requireConfirmation(client, "recording a task policy decision", params);
      const headers = params.idempotency_key ? { "Idempotency-Key": params.idempotency_key } : undefined;
      return client.post(
        `/api/company/tasks/${encode(params.task_id)}/decision`,
        {
          decision_mode: params.decision_mode,
          actor: params.actor?.trim() || client.actor,
          reason: params.reason ?? "",
        },
        { headers },
      );
    },

    company_os_set_task_requires_human: (
      params: WithConfirm & { task_id: string; requires_human: boolean; reason?: string; actor?: string },
    ) => {
      requireConfirmation(client, "changing the task human-review queue", params);
      return client.post(`/api/company/tasks/${encode(params.task_id)}/requires-human`, {
        requires_human: params.requires_human,
        actor: params.actor?.trim() || client.actor,
        reason: params.reason ?? "",
      });
    },

    company_os_search_memory: (
      params: WithCompany & { q?: string; scope?: string; latest_only?: boolean; artifact_type?: string },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/memory`, {
        query: {
          q: params.q,
          scope: params.scope,
          latest_only: params.latest_only,
          artifact_type: params.artifact_type,
        },
      });
    },

    company_os_append_memory: (
      params: WithConfirm &
        WithCompany & {
          title: string;
          body: string;
          scope?: string;
          source?: string;
          kind?: string;
          tags?: string[];
        },
    ) => {
      requireConfirmation(client, "writing company memory", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(`/api/company/companies/${encode(companyId)}/memory`, {
        title: params.title,
        body: params.body,
        scope: params.scope ?? "shared",
        source: params.source ?? "company-os-mcp-server",
        kind: params.kind ?? "general",
        tags: params.tags ?? [],
      });
    },

    company_os_discover_tools: (params: WithCompany & { query: string; limit?: number }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(`/api/company/companies/${encode(companyId)}/tools/discover`, {
        query: params.query,
        limit: params.limit,
      });
    },

    company_os_describe_tool: (params: WithCompany & { tool_key: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/tools/${encode(params.tool_key)}/describe`);
    },

    company_os_call_tool: (
      params: WithConfirm &
        WithCompany & {
          tool_key: string;
          args?: JsonObject;
          discovered_tool_keys: string[];
          described_tool_key: string;
          dry_run?: boolean;
          simulate_pause?: "auth" | "approval";
        },
    ) => {
      const dryRun = params.dry_run ?? true;
      if (!dryRun) requireConfirmation(client, "calling a Company OS catalog tool with dry_run=false", params);
      const companyId = client.requireCompanyId(params.company_id);
      const body: JsonObject = {
        args: params.args ?? {},
        flow: {
          discovered_tool_keys: params.discovered_tool_keys,
          described_tool_key: params.described_tool_key,
          invoked_by: "company-os-mcp-server",
        },
        dry_run: dryRun,
      };
      if (params.simulate_pause) body.simulate_pause = params.simulate_pause;
      return client.post(`/api/company/companies/${encode(companyId)}/tools/${encode(params.tool_key)}/call`, body);
    },

    company_os_resume_tool_execution: (
      params: WithConfirm & WithCompany & { execution_id: string; actor?: string },
    ) => {
      requireConfirmation(client, "resuming a paused Company OS tool execution", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(
        `/api/company/companies/${encode(companyId)}/tools/executions/${encode(params.execution_id)}/resume`,
        { actor: params.actor?.trim() || client.actor },
      );
    },

    company_os_hitl_should_pause: (
      params: WithCompany & { user_ref?: string; action_kind: string; risk_score?: number; context?: JsonObject },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.post("/api/company/hitl/should-pause", {
        company_id: companyId,
        user_ref: params.user_ref?.trim() || client.actor,
        action_kind: params.action_kind,
        risk_score: params.risk_score ?? 0,
        context: params.context ?? {},
      });
    },

    company_os_hitl_record_override: (
      params: WithConfirm &
        WithCompany & {
          user_ref?: string;
          action_kind: string;
          os_decision: "proceed" | "pause";
          human_override: "confirmed" | "blocked" | "modified";
          context?: JsonObject;
          workflow_id?: string;
        },
    ) => {
      requireConfirmation(client, "recording a human override", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post("/api/company/hitl/record-override", {
        company_id: companyId,
        user_ref: params.user_ref?.trim() || client.actor,
        action_kind: params.action_kind,
        os_decision: params.os_decision,
        human_override: params.human_override,
        context: params.context ?? {},
        workflow_id: params.workflow_id ?? null,
      });
    },

    company_os_hitl_preferences: (
      params: WithCompany & { user_ref?: string; action_kind?: string; limit?: number },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get("/api/company/hitl/preferences", {
        query: { company_id: companyId, user_ref: params.user_ref?.trim() || client.actor },
      });
    },

    company_os_list_run_events: (
      params: WithCompany & { run_id: string; after_seq?: number; limit?: number },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/execution-events`, {
        query: { after_seq: params.after_seq, limit: params.limit },
      });
    },
  };
}

export type CompanyOsToolHandlers = ReturnType<typeof createCompanyOsToolHandlers>;
