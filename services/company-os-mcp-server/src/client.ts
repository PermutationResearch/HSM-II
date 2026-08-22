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
  principalToken?: string;
  principalCompanyId?: string;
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
  principalCompanyId?: string;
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
  const defaultCompanyId = firstEnv(env, ["HSM_COMPANY_ID", "COMPANY_OS_COMPANY_ID"]);
  return {
    apiBase: (
      firstEnv(env, [
        "HSM_COMPANY_API_BASE",
        "HSM_COMPANY_API_URL",
        "HSM_API_URL",
        "HSM_HYPERGRAPH_URL",
      ]) ?? "http://127.0.0.1:3847"
    ).replace(/\/+$/, ""),
    bearerToken: firstEnv(env, [
      "HSM_COMPANY_API_BEARER_TOKEN",
      "HSM_COMPANY_API_BEARER",
      "HSM_COMPANY_API_TOKEN",
      "COMPANY_OS_API_TOKEN",
    ]),
    principalToken: firstEnv(env, ["HSM_COMPANY_PRINCIPAL_TOKEN", "HSM_PRINCIPAL_TOKEN"]),
    principalCompanyId:
      firstEnv(env, ["HSM_COMPANY_PRINCIPAL_COMPANY_ID", "COMPANY_OS_PRINCIPAL_COMPANY_ID"]) ?? defaultCompanyId,
    defaultCompanyId,
    actor: firstEnv(env, ["OUROBOROS_ACTOR_ID", "HSM_COMPANY_TASK_ACTOR", "COMPANY_OS_ACTOR"]) ?? "mcp",
    approvalMode: approvalMode === "permissive" ? "permissive" : "strict",
  };
}

export class CompanyOsMcpClient {
  readonly apiBase: string;
  bearerToken?: string;
  principalToken?: string;
  principalCompanyId?: string;
  defaultCompanyId?: string;
  actor: string;
  readonly approvalMode: ApprovalMode;

  private readonly fetchImpl: typeof fetch;
  private readonly timeoutMs: number;
  private readonly apiOrigin: string;

  constructor(options: ClientOptions = {}) {
    const envConfig = resolveConfig();
    this.apiBase = (options.apiBase ?? envConfig.apiBase).replace(/\/+$/, "");
    this.bearerToken = options.bearerToken ?? envConfig.bearerToken;
    this.principalToken = options.principalToken ?? envConfig.principalToken;
    this.principalCompanyId = options.principalCompanyId ?? envConfig.principalCompanyId;
    this.defaultCompanyId = options.defaultCompanyId ?? envConfig.defaultCompanyId;
    this.actor = options.actor ?? envConfig.actor;
    this.approvalMode = options.approvalMode ?? envConfig.approvalMode;
    this.fetchImpl = options.fetchImpl ?? fetch;
    this.timeoutMs = options.timeoutMs ?? 120_000;
    this.apiOrigin = new URL(this.apiBase).origin;
  }

  reloadAuthFromEnv(env: Env = process.env): void {
    const config = resolveConfig(env);
    if (config.apiBase !== this.apiBase) {
      throw new Error("refusing to change Company OS API origin during credential reload");
    }
    this.bearerToken = config.bearerToken;
    this.principalToken = config.principalToken;
    this.principalCompanyId = config.principalCompanyId;
    this.defaultCompanyId = config.defaultCompanyId;
    this.actor = config.actor;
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
    const headers = new Headers({ Accept: "application/json", ...(options.headers ?? {}) });
    headers.delete("x-hsm-principal-token");
    headers.delete("x-hsm-principal-company-id");
    if (this.bearerToken) headers.set("Authorization", `Bearer ${this.bearerToken}`);
    const requestCompanyId = this.requestCompanyId(url, options);
    if (
      this.principalToken &&
      this.principalCompanyId &&
      url.origin === this.apiOrigin &&
      url.pathname.startsWith("/api/company/") &&
      requestCompanyId === this.normalizeCompanyId(this.principalCompanyId)
    ) {
      headers.set("x-hsm-principal-token", this.principalToken);
      headers.set("x-hsm-principal-company-id", this.principalCompanyId);
    }
    const init: RequestInit = {
      method,
      headers,
      signal: AbortSignal.timeout(this.timeoutMs),
      redirect: "error",
    };
    if (options.body !== undefined) {
      headers.set("Content-Type", "application/json");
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

  private url(path: string, query?: Record<string, unknown>): URL {
    const url = new URL(path.startsWith("/") ? `${this.apiBase}${path}` : `${this.apiBase}/${path}`);
    for (const [key, value] of Object.entries(query ?? {})) {
      if (value === undefined || value === null || value === "") continue;
      url.searchParams.set(key, String(value));
    }
    return url;
  }

  private requestCompanyId(url: URL, options: RequestOptions): string | undefined {
    const pathMatch = url.pathname.match(/^\/api\/company\/companies\/([^/]+)(?:\/|$)/);
    if (pathMatch?.[1]) return this.normalizeCompanyId(decodeURIComponent(pathMatch[1]));
    const queryCompanyId = options.query?.company_id;
    if (typeof queryCompanyId === "string" && queryCompanyId.trim()) {
      return this.normalizeCompanyId(queryCompanyId);
    }
    if (options.body && typeof options.body === "object" && "company_id" in options.body) {
      const bodyCompanyId = (options.body as { company_id?: unknown }).company_id;
      if (typeof bodyCompanyId === "string" && bodyCompanyId.trim()) {
        return this.normalizeCompanyId(bodyCompanyId);
      }
    }
    if (options.principalCompanyId?.trim()) return this.normalizeCompanyId(options.principalCompanyId);
    return undefined;
  }

  private normalizeCompanyId(companyId: string): string {
    return companyId.trim().toLowerCase();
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

function assertPhoneHandoffMetadataSafe(value: JsonObject | undefined, field: string): void {
  const visit = (candidate: JsonValue, path: string): void => {
    if (Array.isArray(candidate)) {
      candidate.forEach((item, index) => visit(item, `${path}[${index}]`));
      return;
    }
    if (candidate === null || typeof candidate !== "object") return;
    for (const [key, nested] of Object.entries(candidate)) {
      const normalized = key.toLowerCase().replace(/[^a-z0-9]/g, "");
      const prohibited =
        normalized === "transcript" ||
        normalized === "rawtranscript" ||
        normalized === "fulltranscript" ||
        (normalized === "recording" && typeof nested !== "boolean") ||
        normalized === "recordingaudio" ||
        normalized === "audio" ||
        normalized === "audiobytes" ||
        normalized.includes("password") ||
        normalized.endsWith("secret") ||
        normalized.endsWith("token") ||
        normalized === "apikey";
      if (prohibited) {
        throw new Error(
          `${field} contains prohibited phone-call data at ${path}.${key}. ` +
            "Call handoff tools accept approved summaries and evidence references, never raw transcripts, recordings, credentials, or secrets.",
        );
      }
      visit(nested, `${path}.${key}`);
    }
  };
  if (value) visit(value, field);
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

    company_os_list_tasks: (
      params: WithCompany & { state?: string; agent?: string; limit?: number; offset?: number },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/tasks`, {
        query: { state: params.state, agent: params.agent, limit: params.limit, offset: params.offset },
      });
    },

    company_os_list_task_events: (
      params: WithCompany & { task_id: string; after_seq?: number; limit?: number },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/tasks/${encode(params.task_id)}/events`,
        { query: { after_seq: params.after_seq, limit: params.limit } },
      );
    },

    company_os_list_agent_runs: (
      params: WithCompany & { task_id?: string; status?: string; limit?: number; offset?: number },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/agent-runs`, {
        query: {
          task_id: params.task_id,
          status: params.status,
          limit: params.limit,
          offset: params.offset,
        },
      });
    },

    company_os_get_agent_run: (params: WithCompany & { run_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}`,
      );
    },

    company_os_projection_health: (params: WithCompany) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/flywheel/projection-health`);
    },

    company_os_list_beads_projection_proofs: (
      params: WithCompany & { limit?: number; cursor?: string },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/beads/projection-proofs`, {
        query: { limit: params.limit, cursor: params.cursor },
      });
    },

    company_os_list_beads_outbox: (
      params: WithCompany & {
        status?: "prepared" | "executing" | "applied" | "reconciliation_required" | "refused";
        operation?: "claim" | "close";
        limit?: number;
      },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/beads/outbox`, {
        query: { status: params.status, operation: params.operation, limit: params.limit },
      });
    },

    company_os_get_beads_outbox_operation: (
      params: WithCompany & { operation_id: string },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/beads/outbox/${encode(params.operation_id)}`,
      );
    },

    company_os_list_recovery_executions: (
      params: WithCompany & {
        status?: "pending" | "executing" | "applied" | "failed";
        proposal_task_id?: string;
        limit?: number;
        offset?: number;
      },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/recovery-executions`, {
        query: {
          status: params.status,
          proposal_task_id: params.proposal_task_id,
          limit: params.limit,
          offset: params.offset,
        },
      });
    },

    company_os_upsert_customer: (
      params: WithConfirm &
        WithCompany & {
          external_ref: string;
          name: string;
          email?: string;
          phone_e164?: string;
          organization?: string;
          segment?: string;
          status?: "active" | "prospect" | "churned" | "archived";
          properties?: JsonObject;
        },
    ) => {
      requireConfirmation(client, "creating or updating a customer from a phone call", params);
      assertPhoneHandoffMetadataSafe(params.properties, "properties");
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(`/api/company/companies/${encode(companyId)}/customers`, {
        external_ref: params.external_ref,
        name: params.name,
        email: params.email,
        organization: params.organization,
        segment: params.segment,
        status: params.status ?? "active",
        properties: {
          ...(params.properties ?? {}),
          ...(params.phone_e164 ? { phone_e164: params.phone_e164 } : {}),
          source_system: "voicecommander",
        },
      });
    },

    company_os_create_customer_request: (
      params: WithConfirm &
        WithCompany & {
          customer_id?: string;
          source_ref: string;
          title: string;
          summary?: string;
          request_type?: "bug" | "feature" | "feedback" | "support" | "sales" | "risk" | "other";
          priority?: number;
          evidence_refs: string[];
          intake_meta?: JsonObject;
          created_by?: string;
        },
    ) => {
      requireConfirmation(client, "creating a phone-sourced customer request", params);
      assertPhoneHandoffMetadataSafe(params.intake_meta, "intake_meta");
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(`/api/company/companies/${encode(companyId)}/customer-requests`, {
        customer_id: params.customer_id,
        source: "phone",
        source_ref: params.source_ref,
        title: params.title,
        body: params.summary,
        request_type: params.request_type ?? "other",
        priority: params.priority ?? 0,
        evidence: params.evidence_refs,
        intake_meta: {
          ...(params.intake_meta ?? {}),
          source_system: "voicecommander",
          transport: "phone",
        },
        created_by: params.created_by?.trim() || client.actor,
      });
    },

    company_os_promote_customer_request_to_task: (
      params: WithConfirm &
        WithCompany & { request_id: string; owner_persona?: string; priority?: number; created_by?: string },
    ) => {
      requireConfirmation(client, "promoting a phone customer request into the canonical task and Bead ledger", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(
        `/api/company/companies/${encode(companyId)}/customer-requests/${encode(params.request_id)}/promote-task`,
        {
          owner_persona: params.owner_persona,
          priority: params.priority,
          created_by: params.created_by?.trim() || client.actor,
        },
      );
    },

    company_os_ingest_email_operator_item: (
      params: WithConfirm &
        WithCompany & {
          mailbox: string;
          from_address: string;
          subject: string;
          call_summary: string;
          connector_key?: string;
          thread_id?: string;
          message_id?: string;
          metadata?: JsonObject;
        },
    ) => {
      requireConfirmation(client, "adding a phone follow-up to the email operator queue", params);
      assertPhoneHandoffMetadataSafe(params.metadata, "metadata");
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(`/api/company/companies/${encode(companyId)}/email/operator-queue`, {
        mailbox: params.mailbox,
        from_address: params.from_address,
        subject: params.subject,
        body_text: params.call_summary,
        connector_key: params.connector_key,
        thread_id: params.thread_id,
        message_id: params.message_id,
        metadata: {
          ...(params.metadata ?? {}),
          source: "phone",
          source_system: "voicecommander",
        },
      });
    },

    company_os_propose_email_reply: (
      params: WithConfirm & { item_id: string; suggested_reply: string; agent_name?: string },
    ) => {
      requireConfirmation(client, "proposing a phone follow-up email for human approval", params);
      return client.post(`/api/company/email/operator-queue/${encode(params.item_id)}/propose-reply`, {
        suggested_reply: params.suggested_reply,
        agent_name: params.agent_name?.trim() || "voicecommander",
      });
    },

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
        { headers, principalCompanyId: client.defaultCompanyId },
      );
    },

    company_os_set_task_requires_human: (
      params: WithConfirm & { task_id: string; requires_human: boolean; reason?: string; actor?: string },
    ) => {
      requireConfirmation(client, "changing the task human-review queue", params);
      return client.post(
        `/api/company/tasks/${encode(params.task_id)}/requires-human`,
        {
          requires_human: params.requires_human,
          actor: params.actor?.trim() || client.actor,
          reason: params.reason ?? "",
        },
        { principalCompanyId: client.defaultCompanyId },
      );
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
