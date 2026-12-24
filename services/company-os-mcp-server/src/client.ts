import { createHash, randomUUID } from "node:crypto";
import {
  invokeCompanyOsAction,
  registeredCommandRequest,
  type RegisteredCommandInput,
} from "./action-system.js";

export type JsonValue =
  | string
  | number
  | boolean
  | null
  | JsonValue[]
  | { [key: string]: JsonValue };

export type JsonObject = { [key: string]: JsonValue };

export type Env = Record<string, string | undefined>;

/**
 * `permissive`: automation, no confirmation.
 * `strict`: a human at a keyboard confirms each mutation (`confirm=true`); the
 *   CLI runs here.
 * `bound`: a model-driven session (Remote MCP) whose `confirm` flag is not human
 *   intent; every mutation must cite an approved, unconsumed workflow approval
 *   decided by a human (review finding AG-5).
 */
export type ApprovalMode = "strict" | "permissive" | "bound";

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

export type McpClientReadinessObservation = {
  companyId: string;
  instanceId: string;
  operation: string;
  idempotencyKey: string;
  observedAt?: string;
  protocol?: "mcp_stdio" | "mcp_streamable_http";
};

export type RemoteMcpRefusalObservation = {
  companyId: string;
  requestId: string;
  code: string;
  status: number;
  toolName?: string;
};

const MAX_RESPONSE_BODY_BYTES = Math.max(
  1024,
  Number.parseInt(process.env["HSM_COMPANY_MCP_MAX_RESPONSE_BODY_BYTES"] ?? "1048576", 10) ||
    1_048_576,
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
    super(
      `Approval confirmation required before ${action}. In strict mode a human operator passes confirm=true; in bound mode pass confirm=true to ask a person to approve this exact request, then retry the same call once they have, because confirm=true from a model-driven session is not an approval.`,
    );
    this.name = "ApprovalRequiredError";
  }
}

/**
 * Bound mode: Company OS recorded a pending human approval for this exact
 * request (or found one already pending). Nothing was sent.
 */
export class RemoteApprovalPendingError extends ApprovalRequiredError {
  readonly approvalRequestId: string;
  readonly approvalKey: string;

  constructor(action: string, approvalRequestId: string, approvalKey: string) {
    super(action);
    this.message =
      `Approval required before ${action}: approval request ${approvalRequestId} is waiting for a person in Company OS (Approvals). ` +
      "It covers exactly this request and works once; retry the same call with the same arguments after it is approved.";
    this.name = "RemoteApprovalPendingError";
    this.approvalRequestId = approvalRequestId;
    this.approvalKey = approvalKey;
  }
}

/** Bound mode: a person rejected this exact request recently. Nothing was sent. */
export class RemoteApprovalRejectedError extends Error {
  constructor(action: string, approvalRequestId: string, decidedBy: string) {
    super(
      `A person (${decidedBy || "unknown"}) rejected ${action} (approval request ${approvalRequestId}); it was not sent.`,
    );
    this.name = "RemoteApprovalRejectedError";
  }
}

/** Per-attempt identifiers that do not change what a request does. */
const VOLATILE_REQUEST_KEYS = new Set(["idempotency_key", "idempotencyKey", "invocationId"]);

function canonicalJson(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonicalJson);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.keys(value as Record<string, unknown>)
        .sort()
        .filter((key) => (value as Record<string, unknown>)[key] !== undefined)
        .map((key) => [key, canonicalJson((value as Record<string, unknown>)[key])]),
    );
  }
  return value;
}

/**
 * The external-effect approval key for one exact planned request: company,
 * method, path, query and body, with per-attempt identifiers left out so a
 * retry after approval names the same request.
 */
export function remoteMcpApprovalKey(request: {
  companyId: string;
  method: string;
  path: string;
  query?: Record<string, unknown>;
  body?: unknown;
}): string {
  const body =
    request.body && typeof request.body === "object" && !Array.isArray(request.body)
      ? Object.fromEntries(
          Object.entries(request.body as Record<string, unknown>).filter(
            ([key]) => !VOLATILE_REQUEST_KEYS.has(key),
          ),
        )
      : request.body;
  const canonical = JSON.stringify(
    canonicalJson({
      company_id: request.companyId.trim().toLowerCase(),
      method: request.method.toUpperCase(),
      path: request.path,
      query: request.query ?? null,
      body: body ?? null,
    }),
  );
  return `approval:v1:${createHash("sha256").update(`hsm.company_os.remote_mcp_request.v1\n${canonical}`).digest("hex")}`;
}

export type PlannedMutation = {
  method: string;
  path: string;
  query?: Record<string, unknown>;
  body?: unknown;
  headers?: Record<string, string>;
};

export class PlannedMutationError extends Error {
  readonly plan: PlannedMutation;

  constructor(plan: PlannedMutation) {
    super("dry run: the mutation was planned, not sent");
    this.name = "PlannedMutationError";
    this.plan = plan;
  }
}

function firstEnv(env: Env, keys: string[]): string | undefined {
  for (const key of keys) {
    const value = env[key]?.trim();
    if (value) return value;
  }
  return undefined;
}

async function responseTextLimited(
  res: Response,
  maxBytes = MAX_RESPONSE_BODY_BYTES,
): Promise<string> {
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

/**
 * True only when a 401 says the presented principal token itself was refused.
 * Reauthorizing a CLI session refreshes it, and the host's refresh revokes
 * every other access token of that session, so a 401 for any other reason
 * (a run-capability grant, a missing company binding, a missing credential)
 * must be surfaced unchanged rather than rotate the shared session.
 *
 * Host shapes: the presented-principal gate answers
 * `{ error, code: "principal_token_invalid" }`; in-handler verifications
 * answer `{ error: "invalid, expired, revoked, ... principal token" }`;
 * run-capability refusals answer `{ error: "run_capability_*", message }`.
 */
function rejectsPresentedPrincipalToken(body: unknown): boolean {
  if (typeof body !== "object" || body === null) return false;
  const { error, code } = body as { error?: unknown; code?: unknown };
  const fields = [error, code].filter((value): value is string => typeof value === "string");
  if (fields.some((value) => value.startsWith("run_capability_"))) return false;
  if (fields.includes("principal_token_invalid")) return true;
  return (
    typeof error === "string" &&
    /\b(?:invalid|expired|revoked)\b[^.]*\bprincipal token\b/i.test(error)
  );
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
  const approvalMode = firstEnv(env, [
    "HSM_COMPANY_MCP_APPROVAL_MODE",
    "COMPANY_OS_MCP_APPROVAL_MODE",
  ]);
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
      firstEnv(env, ["HSM_COMPANY_PRINCIPAL_COMPANY_ID", "COMPANY_OS_PRINCIPAL_COMPANY_ID"]) ??
      defaultCompanyId,
    defaultCompanyId,
    actor:
      firstEnv(env, ["OUROBOROS_ACTOR_ID", "HSM_COMPANY_TASK_ACTOR", "COMPANY_OS_ACTOR"]) ?? "mcp",
    approvalMode:
      approvalMode === "permissive" ? "permissive" : approvalMode === "bound" ? "bound" : "strict",
  };
}

/** Credentials a client presents; a reauthorizer returns their replacement. */
export type ClientCredentials = { bearerToken?: string; principalToken?: string };

/**
 * Called once when the host rejects the presented credentials with 401. It
 * returns the session's current credentials (for a CLI session: re-read the
 * shared credential store, refreshing only if no other process already did),
 * or undefined when there is nothing newer to try.
 */
export type ClientReauthorizer = (
  rejected: ClientCredentials,
) => Promise<ClientCredentials | undefined>;

export class CompanyOsMcpClient {
  readonly apiBase: string;
  bearerToken?: string;
  principalToken?: string;
  reauthorize?: ClientReauthorizer;
  private reauthorizing?: Promise<boolean>;
  principalCompanyId?: string;
  defaultCompanyId?: string;
  actor: string;
  readonly approvalMode: ApprovalMode;
  /** When true, every non-GET request throws PlannedMutationError instead of reaching the server. */
  planMutations = false;
  private governedRunAction?: {
    grant: string;
    signature: string;
    actionId: string;
    toolName: string;
  };

  bindGovernedRunAction(binding?: {
    grant: string;
    signature: string;
    actionId: string;
    toolName: string;
  }): void {
    this.governedRunAction = binding;
  }
  /** Bound-mode approval named by the current tool call; consumed by the next mutating request. */
  /** Bound mode: the current tool call asked (confirm=true) for its write to be approved by a person. */
  private boundIntent?: { action: string; tool?: string };
  /**
   * Bound mode only: tools whose own `confirm=true` may stand in for a cited
   * human approval, for exactly one mutating request. The remote bridge sets
   * this from its capped allowlist for its server-held principal (owner
   * decision, 2026-10-15); everywhere else it stays empty.
   */
  remoteConfirmTools: ReadonlySet<string> = new Set();
  private callingTool?: string;
  private confirmedWrite?: string;

  private readonly fetchImpl: typeof fetch;
  private readonly timeoutMs: number;
  private readonly apiOrigin: string;
  private successfulCompanyOsRoundTrips = 0;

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
    if (
      this.principalToken &&
      this.principalCompanyId &&
      this.normalizeCompanyId(resolved) !== this.normalizeCompanyId(this.principalCompanyId)
    ) {
      throw new Error(
        `Company OS principal is bound to ${this.principalCompanyId}; refusing company ${resolved}.`,
      );
    }
    return resolved;
  }

  getSuccessfulCompanyOsRoundTripCount(): number {
    return this.successfulCompanyOsRoundTrips;
  }

  async recordMcpClientReadinessObservation(
    observation: McpClientReadinessObservation,
  ): Promise<unknown> {
    const companyId = this.requireCompanyId(observation.companyId);
    return this.post(
      `/api/company/companies/${encodeURIComponent(companyId)}/setup-readiness/observations`,
      {
        kind: "mcp_client",
        status: "ready",
        observed_at: observation.observedAt ?? new Date().toISOString(),
        idempotency_key: observation.idempotencyKey,
        instance_id: observation.instanceId,
        protocol: observation.protocol ?? "mcp_stdio",
        operation: observation.operation,
      },
    );
  }

  /**
   * Record an authenticated remote transport refusal without making the
   * refusal depend on the receipt write succeeding.
   */
  async recordRemoteMcpRefusal(observation: RemoteMcpRefusalObservation): Promise<unknown> {
    const companyId = this.requireCompanyId(observation.companyId);
    return this.post(
      `/api/company/companies/${encodeURIComponent(companyId)}/governance/events`,
      {
        actor: this.actor,
        action: "tool_admission_refused",
        subject_type: "remote_mcp",
        subject_id: observation.requestId,
        payload: {
          code: observation.code,
          http_status: observation.status,
          tool: observation.toolName ?? null,
          transport: "mcp_streamable_http",
        },
      },
      { principalCompanyId: companyId },
    );
  }

  /**
   * Run the synchronous start of one tool call with its name in view, so
   * `requireConfirmation` (always the handler's first statement) knows which
   * tool asked. Cleared before any await, so concurrent calls cannot borrow it.
   */
  withToolCall<T>(name: string, run: () => T): T {
    const previous = this.callingTool;
    this.callingTool = name;
    try {
      return run();
    } finally {
      this.callingTool = previous;
    }
  }

  /** Bound mode: accept the calling tool's own confirm=true for one write, if it is allow-listed. */
  confirmRemoteWrite(): boolean {
    if (!this.callingTool || !this.remoteConfirmTools.has(this.callingTool)) return false;
    this.confirmedWrite = this.callingTool;
    this.boundIntent = undefined;
    return true;
  }

  /** Bound mode: the current tool call's next write must be admitted by a person on the host. */
  requestHostAdmission(action: string): void {
    this.boundIntent = { action, tool: this.callingTool };
  }

  /**
   * Bound mode: ask Company OS to admit this exact request before sending it.
   * The host consumes a human-approved grant for exactly this request once
   * (200), records a pending request for a person (428), or reports a recent
   * rejection (403); its decider check and receipt live on the host. The
   * intent is consumed whether or not admission succeeds, so one confirmation
   * cannot ride along on a second request.
   */
  private async admitBoundWrite(
    method: string,
    path: string,
    options: RequestOptions,
  ): Promise<void> {
    const intent = this.boundIntent;
    this.boundIntent = undefined;
    if (!intent) throw new ApprovalRequiredError(`${method} ${path}`);
    const companyId = this.requireCompanyId(options.principalCompanyId ?? this.principalCompanyId);
    const approvalKey = remoteMcpApprovalKey({
      companyId,
      method,
      path,
      query: options.query,
      body: options.body,
    });
    const bodyPreview =
      options.body === undefined ? "" : ` ${JSON.stringify(canonicalJson(options.body))}`;
    const summary =
      `${intent.tool ?? "remote MCP"} via ${this.actor}: ${method} ${path}${bodyPreview}`.slice(
        0,
        1_900,
      );
    try {
      await this.send(
        "POST",
        `/api/company/companies/${encodeURIComponent(companyId)}/external-effect-approvals`,
        {
          body: {
            approval_key: approvalKey,
            tool_name: `remote_mcp:${intent.tool ?? "write"}`.slice(0, 128),
            summary,
          },
          principalCompanyId: companyId,
        },
        false,
      );
    } catch (error) {
      if (error instanceof CompanyOsMcpApiError) {
        const body = (error.body ?? {}) as Record<string, unknown>;
        if (error.status === 428 && typeof body.approval_request_id === "string") {
          throw new RemoteApprovalPendingError(
            intent.action,
            body.approval_request_id,
            approvalKey,
          );
        }
        if (error.status === 403 && body.status === "approval_rejected") {
          throw new RemoteApprovalRejectedError(
            intent.action,
            String(body.approval_request_id ?? ""),
            String(body.decided_by ?? ""),
          );
        }
      }
      throw error;
    }
  }

  /** Read one workflow approval from the authoritative inbox, paging as the server directs. */
  async findApprovalRow(
    companyId: string,
    approvalId: string,
  ): Promise<Record<string, unknown> | undefined> {
    let approval: Record<string, unknown> | undefined;
    let offset: number | undefined;
    for (let pageNumber = 0; pageNumber < 51 && !approval; pageNumber += 1) {
      const inbox = await this.get<{ approvals?: unknown; page?: unknown }>(
        `/api/company/companies/${encodeURIComponent(companyId)}/workflow-approvals`,
        { query: { limit: 200, offset }, principalCompanyId: companyId },
      );
      approval = Array.isArray(inbox.approvals)
        ? (inbox.approvals.find((candidate) => {
            return (
              candidate !== null &&
              typeof candidate === "object" &&
              (candidate as { id?: unknown }).id === approvalId
            );
          }) as Record<string, unknown> | undefined)
        : undefined;
      const page =
        inbox.page !== null && typeof inbox.page === "object"
          ? (inbox.page as Record<string, unknown>)
          : undefined;
      const nextOffset = page?.next_offset;
      if (approval || typeof nextOffset !== "number" || !Number.isSafeInteger(nextOffset)) break;
      if (nextOffset < 0 || nextOffset > 10_000 || nextOffset <= (offset ?? -1)) break;
      offset = nextOffset;
    }
    return approval;
  }

  async get<T = unknown>(path: string, options: RequestOptions = {}): Promise<T> {
    return this.request<T>("GET", path, options);
  }

  async post<T = unknown>(
    path: string,
    body?: unknown,
    options: Omit<RequestOptions, "body"> = {},
  ): Promise<T> {
    return this.request<T>("POST", path, { ...options, body });
  }

  async patch<T = unknown>(
    path: string,
    body?: unknown,
    options: Omit<RequestOptions, "body"> = {},
  ): Promise<T> {
    return this.request<T>("PATCH", path, { ...options, body });
  }

  async put<T = unknown>(
    path: string,
    body?: unknown,
    options: Omit<RequestOptions, "body"> = {},
  ): Promise<T> {
    return this.request<T>("PUT", path, { ...options, body });
  }

  /** Only the dedicated world-call endpoint may defer its decision to world policy.
   * A brokered action and a company-bound principal must still accompany it.
   */
  isBrokeredWorldCall(companyId: string): boolean {
    const action = this.governedRunAction;
    return Boolean(
      this.principalToken &&
      this.principalCompanyId &&
      this.normalizeCompanyId(companyId) === this.normalizeCompanyId(this.principalCompanyId) &&
      action?.grant &&
      action.signature &&
      action.actionId &&
      action.toolName === "company_os_world_call",
    );
  }

  async request<T = unknown>(
    method: string,
    path: string,
    options: RequestOptions = {},
  ): Promise<T> {
    if (this.planMutations && method !== "GET") {
      // Captured before any auth header assembly so a plan never carries credentials.
      throw new PlannedMutationError({
        method,
        path,
        query: options.query,
        body: options.body,
        headers: options.headers,
      });
    }
    const worldCompany = /^\/api\/company\/companies\/([^/]+)\/world\/calls$/.exec(path)?.[1];
    const brokeredWorldCall =
      method === "POST" &&
      worldCompany !== undefined &&
      options.principalCompanyId === decodeURIComponent(worldCompany) &&
      this.isBrokeredWorldCall(decodeURIComponent(worldCompany));
    if (this.approvalMode === "bound" && method !== "GET" && !brokeredWorldCall) {
      if (this.confirmedWrite) {
        // One confirmed write per tool call; the host still enforces scope.
        this.confirmedWrite = undefined;
      } else {
        await this.admitBoundWrite(method, path, options);
      }
    }
    return await this.send<T>(method, path, options, false);
  }

  /** Replace rejected credentials once, shared by every request that saw the same rejection. */
  private async refreshRejectedCredentials(rejected: ClientCredentials): Promise<boolean> {
    if (
      this.bearerToken !== rejected.bearerToken ||
      this.principalToken !== rejected.principalToken
    ) {
      return true;
    }
    if (!this.reauthorize) return false;
    if (!this.reauthorizing) {
      const reauthorize = this.reauthorize;
      this.reauthorizing = (async () => {
        const next = await reauthorize(rejected);
        if (
          !next ||
          (next.bearerToken === rejected.bearerToken &&
            next.principalToken === rejected.principalToken)
        ) {
          return false;
        }
        this.bearerToken = next.bearerToken;
        this.principalToken = next.principalToken;
        return true;
      })().finally(() => {
        this.reauthorizing = undefined;
      });
    }
    return await this.reauthorizing;
  }

  private async send<T>(
    method: string,
    path: string,
    options: RequestOptions,
    retried: boolean,
  ): Promise<T> {
    const presented: ClientCredentials = {
      bearerToken: this.bearerToken,
      principalToken: this.principalToken,
    };
    const url = this.url(path, options.query);
    const headers = new Headers({ Accept: "application/json", ...(options.headers ?? {}) });
    headers.delete("x-hsm-principal-token");
    headers.delete("x-hsm-principal-company-id");
    if (this.bearerToken) headers.set("Authorization", `Bearer ${this.bearerToken}`);
    if (this.governedRunAction) {
      headers.set("x-hsm-run-capability-grant", this.governedRunAction.grant);
      headers.set("x-hsm-run-capability-signature", this.governedRunAction.signature);
      headers.set("x-hsm-run-action-id", this.governedRunAction.actionId);
      headers.set("x-hsm-run-tool-name", this.governedRunAction.toolName);
    }
    const requestCompanyId = this.requestCompanyId(url, options);
    const cliProxyPath = "/api/cli-proxy/api/company/";
    const isCliProxyRequest =
      this.apiBase.endsWith("/api/cli-proxy") &&
      url.origin === this.apiOrigin &&
      url.pathname.startsWith(cliProxyPath);
    if (
      isCliProxyRequest &&
      requestCompanyId &&
      this.principalCompanyId &&
      requestCompanyId !== this.normalizeCompanyId(this.principalCompanyId)
    ) {
      throw new Error(
        `Company OS principal is bound to ${this.principalCompanyId}; refusing company ${requestCompanyId}.`,
      );
    }
    if (
      this.principalToken &&
      this.principalCompanyId &&
      url.origin === this.apiOrigin &&
      (url.pathname.startsWith("/api/company/") || isCliProxyRequest) &&
      (requestCompanyId === this.normalizeCompanyId(this.principalCompanyId) ||
        (isCliProxyRequest && requestCompanyId === undefined))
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
    if (
      res.status === 401 &&
      !retried &&
      (presented.bearerToken || presented.principalToken) &&
      rejectsPresentedPrincipalToken(parsed) &&
      (await this.refreshRejectedCredentials(presented))
    ) {
      // The host refuses a revoked credential before acting on the request,
      // so presenting the session's current credential once more is safe.
      return await this.send<T>(method, path, options, true);
    }
    if (!res.ok) {
      const message =
        typeof parsed === "object" && parsed !== null && "error" in parsed
          ? String((parsed as { error?: unknown }).error)
          : res.statusText;
      throw new CompanyOsMcpApiError(res.status, message, parsed);
    }
    if (this.countsAsCompanyOsRoundTrip(url)) {
      this.successfulCompanyOsRoundTrips += 1;
    }
    return parsed as T;
  }

  private countsAsCompanyOsRoundTrip(url: URL): boolean {
    return (
      url.origin === this.apiOrigin &&
      (url.pathname.startsWith("/api/company/") ||
        (this.apiBase.endsWith("/api/cli-proxy") &&
          url.pathname.startsWith("/api/cli-proxy/api/company/"))) &&
      !url.pathname.endsWith("/setup-readiness/observations")
    );
  }

  private url(path: string, query?: Record<string, unknown>): URL {
    const url = new URL(
      path.startsWith("/") ? `${this.apiBase}${path}` : `${this.apiBase}/${path}`,
    );
    for (const [key, value] of Object.entries(query ?? {})) {
      if (value === undefined || value === null || value === "") continue;
      url.searchParams.set(key, String(value));
    }
    return url;
  }

  private requestCompanyId(url: URL, options: RequestOptions): string | undefined {
    const pathMatch = url.pathname.match(
      /^\/(?:api\/cli-proxy\/)?api\/company\/companies\/([^/]+)(?:\/|$)/,
    );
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
    if (options.principalCompanyId?.trim())
      return this.normalizeCompanyId(options.principalCompanyId);
    return undefined;
  }

  private normalizeCompanyId(companyId: string): string {
    return companyId.trim().toLowerCase();
  }
}

type WithCompany = { company_id?: string };
type WithConfirm = { confirm?: boolean; approval_id?: string };

/**
 * Synchronous confirmation gate. `permissive` passes; `strict` needs
 * `confirm=true`; `bound` needs `confirm=true` as intent and then either a
 * capped confirm-gated tool (REMOTE_MCP_CONFIRMABLE_WRITE_TOOLS) or Company OS
 * admitting the exact planned request on its external-effect approval route
 * (`CompanyOsMcpClient.request`): a person decides it, it is consumed once,
 * and the host writes the receipt.
 *
 * `confirm=true` is asserted by whoever calls the tool, which may be a model,
 * so `strict` is an intent check, not an authority boundary. Authority is
 * enforced by Company OS itself: approval decisions are refused for
 * model-driven principals on every decision table, and external effects
 * (sends, catalog mutations, MailOps executors) need a consumed human grant.
 * Use `bound` when the MCP client itself must not mutate without a human
 * approval id.
 */
export function requireConfirmation(
  client: CompanyOsMcpClient,
  action: string,
  params: WithConfirm & WithCompany,
): void {
  if (client.approvalMode === "permissive") return;
  if (client.approvalMode === "strict") {
    if (params.confirm !== true) throw new ApprovalRequiredError(action);
    return;
  }
  // Bound: confirm=true is intent, never authority. A capped confirm-gated
  // write proceeds on it; any other write is admitted by a person on the host.
  if (params.confirm !== true) throw new ApprovalRequiredError(action);
  if (client.confirmRemoteWrite()) return;
  client.requestHostAdmission(action);
}

function encode(value: string): string {
  return encodeURIComponent(value);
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

type ListAgentRunsParams = WithCompany & {
  task_id?: string;
  status?: string;
  limit?: number;
  offset?: number;
};

type RunStoryParams = WithCompany & { run_id: string };

type TraceQueryParams = WithCompany & {
  statement: string;
  limit?: number;
};

type FrameTimelineParams = WithCompany & { run_id: string };

type FrameDiffParams = WithCompany & {
  run_id: string;
  from_frame_id: string;
  to_frame_id: string;
};

type FramePreviewParams = WithCompany & {
  run_id: string;
  frame_id: string;
  operation: "rewind" | "fork" | "replay";
};

type SteerRunParams = WithConfirm &
  WithCompany & {
    run_id: string;
    text: string;
  };

export type RuntimeControlOperation =
  | "interrupt"
  | "cancel_queued_input"
  | "intervene_rules"
  | "permission_response"
  | "permission_preview"
  | "set_model"
  | "inspect_context"
  | "rewind_preview"
  | "rewind_apply"
  | "stop_task"
  | "mcp_status"
  | "mcp_reconnect"
  | "mcp_toggle"
  | "elicitation_response"
  | "detach_tool_call"
  | "undetach_tool_call";

type RuntimeControlParams = WithConfirm &
  WithCompany & {
    run_id: string;
    operation: RuntimeControlOperation;
    idempotency_key: string;
    request_id?: string;
    key_id?: string;
    proof?: string;
    issued_at_ms?: number;
    expires_at_ms?: number;
    payload?: JsonObject;
  };

function canonicalControlJson(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonicalControlJson);
  if (value && typeof value === "object") {
    const object = value as Record<string, unknown>;
    return Object.fromEntries(
      Object.keys(object)
        .sort()
        .map((key) => [key, canonicalControlJson(object[key])]),
    );
  }
  return value;
}

function runtimeControlRequestDigest(input: {
  schema: string;
  request_id: string;
  run_id: string;
  operation: RuntimeControlOperation;
  idempotency_key: string;
  principal: { subject: string; authority: string; capability: string };
  authentication: {
    scheme: string;
    key_id: string;
    issued_at_ms: number;
    expires_at_ms: number;
  };
  payload: JsonObject;
}): string {
  const canonical = JSON.stringify(canonicalControlJson(input));
  return `sha256:${createHash("sha256").update(canonical).digest("hex")}`;
}

function runtimeControlCapability(operation: RuntimeControlOperation): string {
  switch (operation) {
    case "interrupt":
    case "cancel_queued_input":
      return "run:interrupt";
    case "intervene_rules":
      return "run:rule_intervention";
    case "permission_response":
      return "run:permission";
    case "permission_preview":
      return "run:permission_read";
    case "set_model":
      return "run:model_change";
    case "inspect_context":
      return "run:context_read";
    case "rewind_preview":
      return "run:rewind_preview";
    case "rewind_apply":
      return "run:rewind_apply";
    case "stop_task":
      return "task:stop";
    case "mcp_status":
      return "mcp:read";
    case "mcp_reconnect":
    case "mcp_toggle":
      return "mcp:manage";
    case "elicitation_response":
      return "run:elicitation";
    case "detach_tool_call":
    case "undetach_tool_call":
      return "run:tool_detach";
  }
}

function runtimeControlNeedsConfirmation(operation: RuntimeControlOperation): boolean {
  return !["inspect_context", "permission_preview", "mcp_status", "rewind_preview"].includes(
    operation,
  );
}

type McpLifecycleAction = "enable" | "disable" | "reconnect" | "oauth_begin";
type OperatorUtility = "doctor" | "status" | "usage" | "cost" | "mcp" | "context" | "stats";

/**
 * Appends the structured brief fields as the labelled lines the spawn
 * boundary requires (`Scope:`, `Done when:`, `Do not:`). The server hashes the
 * composed text into the spawn key, so retries with the same fields stay
 * idempotent.
 */
export function composeDelegationDirective(params: {
  directive: string;
  scope?: string;
  done_when?: string;
  do_not?: string;
}): string {
  const sections: Array<[string, string | undefined]> = [
    ["Scope", params.scope],
    ["Done when", params.done_when],
    ["Do not", params.do_not],
  ];
  return sections.reduce(
    (directive, [label, value]) =>
      value?.trim() ? `${directive}\n${label}: ${value.trim()}` : directive,
    params.directive.trim(),
  );
}

export function createCompanyOsToolHandlers(client = new CompanyOsMcpClient()) {
  // These helpers are the one route implementation for the canonical read
  // surfaces. The short operator names below are vocabulary aliases, not
  // client-side projections or alternate authority paths.
  const listAgentRuns = (params: ListAgentRunsParams) => {
    const companyId = client.requireCompanyId(params.company_id);
    return client.get(`/api/company/companies/${encode(companyId)}/agent-runs`, {
      query: {
        task_id: params.task_id,
        status: params.status,
        limit: params.limit,
        offset: params.offset,
      },
    });
  };

  const readRunStory = (params: RunStoryParams) => {
    const companyId = client.requireCompanyId(params.company_id);
    return client.get(
      `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/story`,
    );
  };

  const readRunSurfaces = (params: WithCompany & { run_id: string }) => {
    const companyId = client.requireCompanyId(params.company_id);
    return client.get(`/api/company/companies/${encode(companyId)}/surfaces`, {
      query: { runId: params.run_id, limit: 50 },
    });
  };

  const publishSurface = (
    params: WithConfirm &
      WithCompany & {
        run_id?: string;
        surface_id?: string;
        expected_revision?: number;
        content: JsonObject;
        idempotency_key?: string;
      },
  ) => {
    requireConfirmation(client, "publishing a Company OS Surface", params);
    const companyId = client.requireCompanyId(params.company_id);
    const idempotencyKey = params.idempotency_key?.trim() || randomUUID();
    if (
      params.surface_id &&
      (!Number.isSafeInteger(params.expected_revision) || Number(params.expected_revision) < 1)
    ) {
      throw new Error("updating a Surface requires its expected_revision");
    }
    if (!params.surface_id && params.expected_revision !== undefined) {
      throw new Error("expected_revision is only valid when updating a Surface");
    }
    if (params.run_id && params.content.runId !== params.run_id) {
      throw new Error("run_id must match content.runId");
    }
    return client.request(
      params.surface_id ? "PUT" : "POST",
      params.surface_id
        ? `/api/company/companies/${encode(companyId)}/surfaces/${encode(params.surface_id)}`
        : `/api/company/companies/${encode(companyId)}/surfaces`,
      {
        principalCompanyId: companyId,
        body: {
          idempotencyKey,
          ...(params.expected_revision !== undefined
            ? { expectedRevision: params.expected_revision }
            : {}),
          content: params.content,
        },
      },
    );
  };

  const openUI = (
    params: WithConfirm &
      WithCompany & {
        operation: "compile" | "read" | "publish";
        source?: string;
        is_streaming?: boolean;
        surface_id?: string;
        title?: string;
        run_id?: string;
        task_id?: string;
        idempotency_key?: string;
        state?: JsonObject;
      },
  ) => {
    const companyId = client.requireCompanyId(params.company_id);
    const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
    const identity = (value: string | undefined, field: string) => {
      if (!value || !uuid.test(value)) throw new Error(`${field} must be a UUID`);
      return value;
    };
    identity(companyId, "company_id");
    const body: JsonObject = { operation: params.operation, companyId };
    if (params.operation === "read") {
      body.surfaceId = identity(params.surface_id, "surface_id");
    } else if (params.operation === "compile" || params.operation === "publish") {
      if (
        typeof params.source !== "string" ||
        Buffer.byteLength(params.source, "utf8") > 256 * 1024
      ) {
        throw new Error("source must be text of at most 256 KiB");
      }
      body.source = params.source;
      if (params.operation === "compile") {
        body.isStreaming = params.is_streaming === true;
      } else {
        body.runId = identity(params.run_id, "run_id");
        if (
          typeof params.title !== "string" ||
          !params.title.trim() ||
          Buffer.byteLength(params.title, "utf8") > 160
        ) {
          throw new Error("publish requires a title of at most 160 UTF-8 bytes");
        }
        const key = params.idempotency_key;
        if (!key?.trim() || key.length > 128 || /[\u0000-\u001f\u007f]/.test(key)) {
          throw new Error("publish requires an idempotency_key of 1–128 printable characters");
        }
        body.title = params.title;
        body.idempotencyKey = key;
        body.state = params.state ?? {};
        if (params.task_id !== undefined) body.taskId = identity(params.task_id, "task_id");
      }
    } else {
      throw new Error("Unsupported OpenUI operation; operators own save and submit");
    }
    requireConfirmation(client, "requesting an authenticated Company OS OpenUI projection", params);
    return client.post(`/api/company/companies/${encode(companyId)}/openui`, body, {
      principalCompanyId: companyId,
    });
  };

  const queryTraces = (params: TraceQueryParams) => {
    const companyId = client.requireCompanyId(params.company_id);
    return client.post(
      `/api/company/companies/${encode(companyId)}/traces/query`,
      { statement: params.statement, limit: params.limit },
      { principalCompanyId: companyId },
    );
  };

  const readFrameTimeline = (params: FrameTimelineParams) => {
    const companyId = client.requireCompanyId(params.company_id);
    return client.get(
      `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/workflow-frames/timeline`,
    );
  };

  const readFrameDiff = (params: FrameDiffParams) => {
    const companyId = client.requireCompanyId(params.company_id);
    return client.get(
      `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/workflow-frames/diff`,
      { query: { from_frame_id: params.from_frame_id, to_frame_id: params.to_frame_id } },
    );
  };

  const readFramePreview = (params: FramePreviewParams) => {
    const companyId = client.requireCompanyId(params.company_id);
    return client.get(
      `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/workflow-frames/${encode(params.frame_id)}/operations/preview`,
      { query: { operation: params.operation } },
    );
  };

  const steerRun = (params: SteerRunParams) => {
    requireConfirmation(client, "steering a live Company OS run", params);
    const companyId = client.requireCompanyId(params.company_id);
    return client.post(
      `/api/company/companies/${encode(companyId)}/runs/${encode(params.run_id)}/steer`,
      { text: params.text },
      { principalCompanyId: companyId },
    );
  };

  const findApproval = async (params: WithCompany & { approval_id: string }) => {
    const companyId = client.requireCompanyId(params.company_id);
    const approval = await client.findApprovalRow(companyId, params.approval_id);
    if (!approval)
      throw new Error(`approval ${params.approval_id} was not present in the authoritative inbox`);
    return { approval, companyId };
  };

  const dispatchRegisteredCommand = (params: RegisteredCommandInput) => {
    requireConfirmation(client, "dispatching a governed Company OS command", params);
    const companyId = client.requireCompanyId(params.company_id);
    const idempotencyKey = params.idempotency_key?.trim();
    return client.post(
      `/api/company/companies/${encode(companyId)}/commands/dispatch`,
      registeredCommandRequest(params, "mcp"),
      {
        principalCompanyId: companyId,
        ...(idempotencyKey ? { headers: { "Idempotency-Key": idempotencyKey } } : {}),
      },
    );
  };

  return {
    company_os_health: () => client.get("/api/company/health"),

    company_os_operator_vocabulary: () => client.get("/api/company/operator-vocabulary"),

    company_os_operator_utilities: () => client.get("/api/company/operator-utilities"),

    company_os_operator_utility: (
      params: WithCompany & {
        utility: OperatorUtility;
        run_id?: string;
        limit?: number;
      },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/operator/${encode(params.utility)}`,
        { query: { run_id: params.run_id, limit: params.limit } },
      );
    },

    company_os_mcp_connectors: (params: WithCompany) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/mcp/connectors`);
    },

    company_os_mcp_connector: (params: WithCompany & { connector_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/mcp/connectors/${encode(params.connector_id)}`,
      );
    },

    company_os_mcp_resources: (params: WithCompany & { connector_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/mcp/connectors/${encode(params.connector_id)}/resources`,
      );
    },

    company_os_mcp_prompts: (params: WithCompany & { connector_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/mcp/connectors/${encode(params.connector_id)}/prompts`,
      );
    },

    company_os_mcp_lifecycle: (
      params: WithConfirm &
        WithCompany & {
          connector_id: string;
          action: McpLifecycleAction;
          idempotency_key?: string;
          response?: JsonObject;
        },
    ) => {
      requireConfirmation(client, `MCP connector ${params.action}`, params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(
        `/api/company/companies/${encode(companyId)}/mcp/connectors/${encode(params.connector_id)}/lifecycle`,
        {
          action: params.action,
          idempotency_key: params.idempotency_key,
          response: params.response,
        },
        { principalCompanyId: companyId },
      );
    },

    company_os_mcp_elicitation: (
      params: WithConfirm &
        WithCompany & {
          connector_id: string;
          idempotency_key?: string;
          response?: JsonObject;
        },
    ) => {
      requireConfirmation(client, "MCP elicitation response", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(
        `/api/company/companies/${encode(companyId)}/mcp/connectors/${encode(params.connector_id)}/elicitation`,
        {
          action: "elicitation_response",
          idempotency_key: params.idempotency_key,
          response: params.response,
        },
        { principalCompanyId: companyId },
      );
    },

    /**
     * One typed, idempotent bridge for the bidirectional runtime-control
     * protocol. The Company OS API performs the transport admission check;
     * this adapter only supplies the caller-bound principal and never treats a
     * provider refusal as a successful effect.
     */
    company_os_runtime_control: (params: RuntimeControlParams) => {
      if (runtimeControlNeedsConfirmation(params.operation)) {
        requireConfirmation(client, `runtime control ${params.operation}`, params);
      }
      const companyId = client.requireCompanyId(params.company_id);
      const now = Date.now();
      const requestId = params.request_id?.trim() || randomUUID();
      const issuedAt = params.issued_at_ms ?? now - 1_000;
      const expiresAt = params.expires_at_ms ?? now + 60_000;
      if (
        !Number.isSafeInteger(issuedAt) ||
        !Number.isSafeInteger(expiresAt) ||
        expiresAt <= issuedAt
      ) {
        throw new Error(
          "runtime control authentication window must be a valid increasing millisecond range",
        );
      }
      const payload = params.payload ?? {};
      const principal = {
        subject: client.actor,
        authority: "company_os_mcp",
        capability: runtimeControlCapability(params.operation),
      };
      const authentication = {
        scheme: "verified_mutation_admission",
        key_id: params.key_id?.trim() || "company-os-mcp-transport",
        issued_at_ms: issuedAt,
        expires_at_ms: expiresAt,
      };
      const requestDigest = runtimeControlRequestDigest({
        schema: "hsm.company_os.runtime_control.v1",
        request_id: requestId,
        run_id: params.run_id,
        operation: params.operation,
        idempotency_key: params.idempotency_key,
        principal,
        authentication,
        payload,
      });
      return client.post(
        `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/control`,
        {
          schema: "hsm.company_os.runtime_control.v1",
          request_id: requestId,
          run_id: params.run_id,
          operation: params.operation,
          idempotency_key: params.idempotency_key,
          principal,
          authentication: {
            ...authentication,
            // The verified principal header is the authenticating transport
            // proof. This field is an opaque non-secret correlation marker.
            proof: params.proof?.trim() || `transport:${requestId}`,
            request_digest: requestDigest,
          },
          payload,
        },
        { principalCompanyId: companyId },
      );
    },

    company_os_list_companies: async () => {
      if (!client.principalToken || !client.principalCompanyId) {
        return client.get("/api/company/companies");
      }
      const companyId = client.requireCompanyId(client.principalCompanyId);
      const result = await client.get<{ company: JsonValue }>(
        `/api/company/companies/${encode(companyId)}`,
      );
      return { companies: [result.company] };
    },

    company_os_get_company: (params: WithCompany) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}`);
    },

    company_os_get_document_profile: (params: WithCompany) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/document-profile`, {
        principalCompanyId: companyId,
      });
    },

    company_os_set_document_profile: (
      params: WithConfirm & WithCompany & { document_profile: JsonValue },
    ) => {
      requireConfirmation(client, "updating the governed company document profile", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.put(
        `/api/company/companies/${encode(companyId)}/document-profile`,
        { document_profile: params.document_profile },
        { principalCompanyId: companyId },
      );
    },

    company_os_dashboard: async (params: WithCompany) => {
      const companyId = client.requireCompanyId(params.company_id);
      const snapshot = await client.get<JsonObject>(
        `/api/company/companies/${encode(companyId)}/dashboard`,
      );
      if (!("service" in snapshot)) return snapshot;
      // OMP bounds displayed tool output by columns. Keep the server-authored
      // identity visible without dropping or inventing any dashboard fields.
      return { service: snapshot.service, ...snapshot };
    },

    company_os_list_tasks: (
      params: WithCompany & { state?: string; agent?: string; limit?: number; offset?: number },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/tasks`, {
        query: {
          state: params.state,
          agent: params.agent,
          limit: params.limit,
          offset: params.offset,
        },
      });
    },

    company_os_get_task: (params: WithCompany & { task_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/tasks/${encode(params.task_id)}`,
        { principalCompanyId: companyId },
      );
    },

    company_os_assign_task: (
      params: WithConfirm & WithCompany & { task_id: string; agent: string },
    ) => {
      requireConfirmation(client, `assigning governed Company OS task ${params.task_id}`, params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.patch(
        `/api/company/tasks/${encode(params.task_id)}/context`,
        { owner_persona: params.agent, actor: client.actor },
        { principalCompanyId: companyId },
      );
    },

    company_os_list_approvals: (
      params: WithCompany & { status?: string; limit?: number; offset?: number },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/workflow-approvals`, {
        query: { status: params.status, limit: params.limit, offset: params.offset },
        principalCompanyId: companyId,
      });
    },

    company_os_show_approval: async (params: WithCompany & { approval_id: string }) => {
      return (await findApproval(params)).approval;
    },

    company_os_decide_approval: async (
      params: WithConfirm &
        WithCompany & { approval_id: string; decision: "approved" | "rejected"; reason?: string },
    ) => {
      if (client.approvalMode === "bound") {
        throw new Error(
          `workflow approval ${params.approval_id} must be decided by a human in the Console or CLI; a model-driven MCP session cannot decide approvals in bound mode`,
        );
      }
      requireConfirmation(client, `deciding workflow approval ${params.approval_id}`, params);
      const { approval, companyId } = await findApproval(params);
      const decisionContract = approval.decision_contract;
      const contract =
        decisionContract !== null && typeof decisionContract === "object"
          ? (decisionContract as Record<string, unknown>)
          : undefined;
      const envelopeValue = contract?.envelope;
      const envelope =
        envelopeValue !== null && typeof envelopeValue === "object"
          ? (envelopeValue as Record<string, unknown>)
          : undefined;
      const digestsValue = envelope?.digests;
      const digests =
        digestsValue !== null && typeof digestsValue === "object"
          ? (digestsValue as Record<string, unknown>)
          : undefined;
      const revision = envelope?.presentation_revision;
      const verifiable = contract?.classification === "verifiable";
      if (
        verifiable &&
        (typeof digests?.subject !== "string" ||
          typeof digests.presentation !== "string" ||
          typeof digests.request !== "string" ||
          typeof revision !== "number")
      ) {
        throw new Error(
          `approval ${params.approval_id} has an incomplete authoritative decision envelope`,
        );
      }
      return client.post(
        `/api/company/companies/${encode(companyId)}/workflow-approvals/${encode(params.approval_id)}/decision`,
        {
          decision: params.decision,
          reason: params.reason,
          ...(verifiable
            ? {
                subject_digest: digests?.subject,
                presentation_digest: digests?.presentation,
                request_digest: digests?.request,
                presentation_revision: revision,
                source_channel: "company_os_api",
                idempotency_key: `company-os-cli:${params.approval_id}:${params.decision}`,
              }
            : {}),
        },
        { principalCompanyId: companyId },
      );
    },

    company_os_list_receipts: async (params: WithCompany & { limit?: number }) => {
      const companyId = client.requireCompanyId(params.company_id);
      const reply = await client.get(`/api/company/companies/${encode(companyId)}/receipts`, {
        principalCompanyId: companyId,
      });
      // The host always sends its newest few hundred, which is far too much for an agent to read.
      const receipts = (reply as { receipts?: unknown } | null)?.receipts;
      if (params.limit === undefined || !Array.isArray(receipts) || receipts.length <= params.limit)
        return reply;
      return {
        ...(reply as object),
        receipts: receipts.slice(0, params.limit),
        omitted: receipts.length - params.limit,
      };
    },

    company_os_show_receipt: (params: WithCompany & { receipt_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/receipts/${encode(params.receipt_id)}`,
        { principalCompanyId: companyId },
      );
    },

    company_os_world_inspect: async (
      params: WithCompany & { include_guide?: boolean; state_prefix?: string },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      const base = `/api/company/companies/${encode(companyId)}/world`;
      const world = await client.get(base, { principalCompanyId: companyId });
      const guide = params.include_guide
        ? await client.get(`${base}/guide`, { principalCompanyId: companyId })
        : undefined;
      const state =
        params.state_prefix === undefined
          ? undefined
          : await client.get(`${base}/state?prefix=${encode(params.state_prefix)}`, {
              principalCompanyId: companyId,
            });
      return {
        world,
        ...(guide === undefined ? {} : { guide }),
        ...(state === undefined ? {} : { state }),
      };
    },

    company_os_world_history: async (params: WithCompany & { name: string; limit?: number }) => {
      const companyId = client.requireCompanyId(params.company_id);
      const base = `/api/company/companies/${encode(companyId)}/world`;
      const name = encode(params.name);
      const limit = Math.min(Math.max(Math.trunc(params.limit ?? 20), 1), 200);
      const versions = await client.get(`${base}/definitions?name=${name}&limit=50`, {
        principalCompanyId: companyId,
      });
      const events = await client.get(`${base}/events?name=${name}&limit=${limit}`, {
        principalCompanyId: companyId,
      });
      return { versions, events };
    },

    company_os_world_propose: (
      params: WithConfirm &
        WithCompany & {
          source: string;
          examples: JsonValue[];
          intent?: string;
          repairs_version_id?: string;
          repair_of_error?: JsonObject;
        },
    ) => {
      requireConfirmation(client, "proposing a living-world definition", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(
        `/api/company/companies/${encode(companyId)}/world/definitions`,
        {
          source: params.source,
          examples: params.examples,
          ...(params.intent ? { intent: params.intent } : {}),
          ...(params.repairs_version_id ? { repairs_version_id: params.repairs_version_id } : {}),
          ...(params.repair_of_error ? { repair_of_error: params.repair_of_error } : {}),
        },
        { principalCompanyId: companyId },
      );
    },

    company_os_world_call: (
      params: WithConfirm &
        WithCompany & { name?: string; args?: JsonValue[]; expression?: string; dry_run?: boolean },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      if (!client.isBrokeredWorldCall(companyId))
        requireConfirmation(client, "calling a living-world definition", params);
      const hasName = typeof params.name === "string" && params.name.trim() !== "";
      const hasExpression =
        typeof params.expression === "string" && params.expression.trim() !== "";
      if (hasName === hasExpression) {
        throw new Error("give either a definition name (with args) or an expression");
      }
      return client.post(
        `/api/company/companies/${encode(companyId)}/world/calls`,
        {
          ...(hasName
            ? { name: params.name, args: params.args ?? [] }
            : { expression: params.expression }),
          ...(params.dry_run !== undefined ? { dry_run: params.dry_run } : {}),
        },
        { principalCompanyId: companyId },
      );
    },

    company_os_world_request: (params: WithConfirm & WithCompany & { intent: string }) => {
      requireConfirmation(client, "requesting a living-world capability", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(
        `/api/company/companies/${encode(companyId)}/world/requests`,
        { intent: params.intent },
        { principalCompanyId: companyId },
      );
    },

    company_os_verify_receipt: (params: WithCompany & { receipt_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/receipts/${encode(params.receipt_id)}/verify`,
        { principalCompanyId: companyId },
      );
    },

    company_os_verify_task: (params: WithCompany & { task_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/tasks/${encode(params.task_id)}/verify`,
        { principalCompanyId: companyId },
      );
    },

    company_os_verify_run: (params: WithCompany & { run_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/verify`,
        { principalCompanyId: companyId },
      );
    },

    company_os_create_task: (
      params: WithConfirm &
        WithCompany & {
          title: string;
          specification?: string;
          owner_persona?: string;
          priority?: number;
          capability_refs?: JsonValue[];
          source?: string;
          source_ref?: string;
          dedupe_keys?: string[];
          idempotency_key?: string;
        },
    ) => {
      requireConfirmation(client, "creating a governed Company OS task", params);
      const companyId = client.requireCompanyId(params.company_id);
      const idempotencyKey = params.idempotency_key?.trim();
      return client.post(
        `/api/company/companies/${encode(companyId)}/tasks`,
        {
          title: params.title,
          specification: params.specification,
          owner_persona: params.owner_persona,
          priority: params.priority,
          capability_refs: params.capability_refs,
          source: params.source,
          source_ref: params.source_ref,
          dedupe_keys: params.dedupe_keys,
          actor: client.actor,
        },
        idempotencyKey ? { headers: { "Idempotency-Key": idempotencyKey } } : {},
      );
    },

    company_os_execute_task: (
      params: WithConfirm &
        WithCompany & {
          task_id: string;
          prompt?: string;
          skill_slug?: string;
          risk_level?: string;
          backend?: string;
          worker_lane?: string;
          resume_if_stale?: boolean;
          host_model_binding?: JsonObject;
          idempotency_key: string;
        },
    ) => {
      requireConfirmation(client, "executing a governed Company OS task", params);
      const companyId = client.requireCompanyId(params.company_id);
      const idempotencyKey = params.idempotency_key.trim();
      if (!idempotencyKey) throw new Error("idempotency_key is required for task execution");
      return client.post(
        `/api/company/tasks/${encode(params.task_id)}/execute-worker`,
        {
          ...(client.actor === "mcp" ? {} : { actor: client.actor }),
          prompt: params.prompt,
          skill_slug: params.skill_slug,
          risk_level: params.risk_level,
          backend: params.backend,
          worker_lane: params.worker_lane,
          resume_if_stale: params.resume_if_stale ?? false,
          host_model_binding: params.host_model_binding,
        },
        {
          principalCompanyId: companyId,
          headers: { "Idempotency-Key": idempotencyKey },
        },
      );
    },

    company_os_dispatch_command: dispatchRegisteredCommand,

    company_os_action: async (
      params: WithCompany &
        WithConfirm & {
          action: "cockpit.refresh" | "workspace.start" | "command.dispatch";
          command?: RegisteredCommandInput;
        },
    ) => {
      if (params.action === "workspace.start") {
        throw new Error("workspace.start requires a trusted local operator host");
      }
      const companyId = client.requireCompanyId(params.company_id);
      if (params.action === "command.dispatch" && !params.command)
        throw new Error("command.dispatch requires command");
      const input =
        params.action === "command.dispatch"
          ? {
              action: params.action,
              command: { ...params.command!, company_id: companyId, confirm: params.confirm },
            }
          : { action: params.action };
      const completion = await invokeCompanyOsAction(input, {
        refreshCockpit: async () => {
          const [health, status] = await Promise.all([
            client.get("/api/company/health"),
            client.get(`/api/company/companies/${encode(companyId)}/operator/status`),
          ]);
          return {
            source: "authenticated_host",
            company_id: companyId,
            health,
            status,
            local_provider_credentials: "not_observed",
          };
        },
        dispatchCommand: dispatchRegisteredCommand,
      }).completion;
      if (completion.status === "failed")
        throw new Error(completion.error ?? "Company OS action failed");
      return completion;
    },

    company_os_set_task_state: (
      params: WithConfirm &
        WithCompany & {
          task_id: string;
          state: "done" | "closed" | "cancelled" | "open" | "blocked" | "waiting_admin";
          reason?: string;
        },
    ) => {
      requireConfirmation(client, `changing a governed Company OS task to ${params.state}`, params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.patch(
        `/api/company/tasks/${encode(params.task_id)}/state`,
        { state: params.state, actor: client.actor, reason: params.reason },
        { principalCompanyId: companyId },
      );
    },

    company_os_delegate_subagent: (
      params: WithConfirm &
        WithCompany & {
          parent_run_id: string;
          role: "scout" | "researcher" | "reviewer" | "oracle" | "worker";
          directive: string;
          scope?: string;
          done_when?: string;
          do_not?: string;
          spawn_key?: string;
          approval_event_id?: string;
          dispatch?: boolean;
        },
    ) => {
      requireConfirmation(client, "delegating a governed subagent", params);
      const companyId = client.requireCompanyId(params.company_id);
      return (async () => {
        const spawn = await client.post<{ spawn_id?: unknown } & JsonObject>(
          `/api/company/companies/${encode(companyId)}/runs/${encode(params.parent_run_id)}/subagents`,
          {
            role: params.role,
            directive: composeDelegationDirective(params),
            spawn_key: params.spawn_key,
            approval_event_id: params.approval_event_id,
            confirm: params.confirm === true,
          },
          { principalCompanyId: companyId },
        );
        if (typeof spawn.spawn_id !== "string" || !spawn.spawn_id.trim()) {
          throw new Error("Company OS subagent preparation returned no spawn_id");
        }
        if (params.dispatch === false) return { spawn };
        const dispatch = await client.post<JsonValue>(
          `/api/company/companies/${encode(companyId)}/subagent-spawns/${encode(spawn.spawn_id)}/execute`,
          { resume_if_stale: false },
          { principalCompanyId: companyId },
        );
        return { spawn, dispatch };
      })();
    },

    company_os_chat_history_zoom: (
      params: WithCompany & {
        thread_id?: string;
        node_id?: string;
        start_turn_seq?: number;
        end_turn_seq?: number;
        query?: string;
        limit?: number;
      },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/companion-history/zoom`, {
        query: {
          thread_id: params.thread_id,
          node_id: params.node_id,
          start_turn_seq: params.start_turn_seq,
          end_turn_seq: params.end_turn_seq,
          query: params.query,
          limit: params.limit,
        },
        principalCompanyId: companyId,
      });
    },

    company_os_list_task_events: (
      params: WithCompany & { task_id: string; after_seq?: number; limit?: number },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/tasks/${encode(params.task_id)}/events`,
        {
          query: { after_seq: params.after_seq, limit: params.limit },
          principalCompanyId: companyId,
        },
      );
    },

    company_os_append_task_evidence: (
      params: WithConfirm &
        WithCompany & {
          task_id: string;
          summary: string;
          operation_id: string;
          verification: JsonObject;
          actor?: string;
        },
    ) => {
      requireConfirmation(
        client,
        "recording verified operation evidence in the canonical task trail",
        params,
      );
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(
        `/api/company/tasks/${encode(params.task_id)}/stigmergic-note`,
        {
          text: params.summary,
          actor: params.actor?.trim() || client.actor,
          meta: {
            kind: "mcp_operation_evidence",
            operation_id: params.operation_id,
            verification: params.verification,
          },
        },
        { principalCompanyId: companyId },
      );
    },

    company_os_list_agent_runs: listAgentRuns,

    // Smithers-inspired short names delegate to the same server-authoritative
    // read handler; they do not create a second projection or route.
    company_os_ps: listAgentRuns,

    company_os_get_agent_run: (params: WithCompany & { run_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}`,
      );
    },

    company_os_run_story: readRunStory,
    company_os_list_run_surfaces: readRunSurfaces,
    company_os_publish_surface: publishSurface,
    company_os_openui: openUI,
    company_os_trace_query: queryTraces,
    company_os_inspect: readRunStory,
    company_os_what: readRunStory,
    company_os_why: readRunStory,

    company_os_workflow_frame_timeline: readFrameTimeline,
    company_os_timeline: readFrameTimeline,

    company_os_workflow_frame_diff: readFrameDiff,
    company_os_diff: readFrameDiff,

    company_os_workflow_frame_operation_preview: readFramePreview,
    company_os_preview: readFramePreview,
    // Rewind and replay are intentionally preview-only aliases until their
    // governed successor execution paths settle. They never mutate history.
    company_os_rewind: (params: WithCompany & { run_id: string; frame_id: string }) =>
      readFramePreview({ ...params, operation: "rewind" }),
    company_os_replay: (params: WithCompany & { run_id: string; frame_id: string }) =>
      readFramePreview({ ...params, operation: "replay" }),
    company_os_steer: steerRun,

    /**
     * Hard USD ceiling for a run tree. The API resolves the run's root and
     * upserts the ceiling under the task authority lock; the runtime refuses
     * the next model call of any run in the tree once spend reaches it.
     */
    /**
     * Governed model escalation. `fork: false` (default) records the request
     * behind the swap-parity gate; `fork: true` promotes the pending request
     * into its two-branch successor fork at the run's terminal frame.
     */
    company_os_escalate_model: (
      params: WithConfirm &
        WithCompany & {
          run_id: string;
          model: string;
          provider?: string;
          effort?: "low" | "medium" | "high" | "max";
          reason?: string;
          fork?: boolean;
        },
    ) => {
      requireConfirmation(client, "requesting a governed model escalation", params);
      const companyId = client.requireCompanyId(params.company_id);
      const base = `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/escalate-model`;
      if (params.fork) {
        return client.post(`${base}/fork`, {}, { principalCompanyId: companyId });
      }
      return client.post(
        base,
        {
          model: params.model,
          provider: params.provider,
          effort: params.effort,
          reason: params.reason,
        },
        { principalCompanyId: companyId },
      );
    },

    company_os_set_run_tree_budget: (
      params: WithConfirm &
        WithCompany & { run_id: string; ceiling_micros: number; reason?: string },
    ) => {
      requireConfirmation(client, "setting a Company OS run-tree spend ceiling", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(
        `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/tree-budget`,
        { ceiling_micros: params.ceiling_micros, reason: params.reason },
        { principalCompanyId: companyId },
      );
    },

    company_os_pause_run: (
      params: WithConfirm &
        WithCompany & {
          run_id: string;
          reason?: string;
          deadline_ms?: number;
          idempotency_key?: string;
        },
    ) => {
      requireConfirmation(client, `pausing governed Company OS run ${params.run_id}`, params);
      const companyId = client.requireCompanyId(params.company_id);
      const idempotencyKey = params.idempotency_key?.trim();
      return client.post(
        `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/pause`,
        { reason: params.reason, deadline_ms: params.deadline_ms },
        {
          principalCompanyId: companyId,
          ...(idempotencyKey ? { headers: { "Idempotency-Key": idempotencyKey } } : {}),
        },
      );
    },

    company_os_resume_run: (
      params: WithConfirm &
        WithCompany & { run_id: string; reason?: string; idempotency_key?: string },
    ) => {
      requireConfirmation(client, `resuming governed Company OS run ${params.run_id}`, params);
      const companyId = client.requireCompanyId(params.company_id);
      const idempotencyKey = params.idempotency_key?.trim();
      // The operator-hold release. `/resume` is the worker's claim-bound
      // resume and refuses a request without a claim_id.
      return client.post(
        `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/wait-resume`,
        { reason: params.reason },
        {
          principalCompanyId: companyId,
          ...(idempotencyKey ? { headers: { "Idempotency-Key": idempotencyKey } } : {}),
        },
      );
    },

    company_os_prepare_successor_fork: (
      params: WithConfirm &
        WithCompany & {
          run_id: string;
          frame_id: string;
          source_checkpoint_id: string;
          branches: Array<{ label: string; workspace_slug: string; budget_scope: string }>;
        },
    ) => {
      requireConfirmation(client, "preparing a governed successor fork", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(
        `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/workflow-frames/${encode(params.frame_id)}/successor/prepare`,
        {
          source_checkpoint_id: params.source_checkpoint_id,
          branches: params.branches,
        },
        { principalCompanyId: companyId },
      );
    },

    company_os_select_run_fork_winner: (
      params: WithConfirm &
        WithCompany & {
          fork_id: string;
          winner_branch_id: string;
          rationale: string;
        },
    ) => {
      requireConfirmation(client, "selecting a governed run-fork winner", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(
        `/api/company/companies/${encode(companyId)}/run-forks/${encode(params.fork_id)}/select`,
        {
          winner_branch_id: params.winner_branch_id,
          rationale: params.rationale,
        },
        { principalCompanyId: companyId },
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
        principalCompanyId: companyId,
      });
    },

    company_os_get_beads_outbox_operation: (params: WithCompany & { operation_id: string }) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/beads/outbox/${encode(params.operation_id)}`,
        { principalCompanyId: companyId },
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
        WithCompany & {
          request_id: string;
          owner_persona?: string;
          priority?: number;
          created_by?: string;
        },
    ) => {
      requireConfirmation(
        client,
        "promoting a phone customer request into the canonical task and Bead ledger",
        params,
      );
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
      return client.post(
        `/api/company/email/operator-queue/${encode(params.item_id)}/propose-reply`,
        {
          suggested_reply: params.suggested_reply,
          agent_name: params.agent_name?.trim() || "voicecommander",
        },
        { principalCompanyId: client.defaultCompanyId },
      );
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
      const headers = params.idempotency_key
        ? { "Idempotency-Key": params.idempotency_key }
        : undefined;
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
      params: WithConfirm & {
        task_id: string;
        requires_human: boolean;
        reason?: string;
        actor?: string;
      },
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
      params: WithCompany & {
        q?: string;
        scope?: string;
        latest_only?: boolean;
        artifact_type?: string;
      },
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

    company_os_resolve_context: (
      params: WithCompany & { task_id?: string; query?: string; phase?: string },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(`/api/company/companies/${encode(companyId)}/context/resolve`, {
        query: { task_id: params.task_id, query: params.query, phase: params.phase },
        principalCompanyId: companyId,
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
      return client.get(
        `/api/company/companies/${encode(companyId)}/tools/${encode(params.tool_key)}/describe`,
      );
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
      if (!dryRun)
        requireConfirmation(client, "calling a Company OS catalog tool with dry_run=false", params);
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
      return client.post(
        `/api/company/companies/${encode(companyId)}/tools/${encode(params.tool_key)}/call`,
        body,
      );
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
      params: WithCompany & {
        user_ref?: string;
        action_kind: string;
        risk_score?: number;
        context?: JsonObject;
      },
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
      params: WithCompany & {
        run_id: string;
        after_seq?: number;
        through_seq?: number;
        limit?: number;
      },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/agent-runs/${encode(params.run_id)}/execution-events`,
        {
          query: {
            after_seq: params.after_seq,
            through_seq: params.through_seq,
            limit: params.limit,
          },
        },
      );
    },

    company_os_instance_send: (
      params: WithCompany &
        WithConfirm & { to: string; body: string; subject?: string; idempotency_key?: string },
    ) => {
      requireConfirmation(client, "sending a message to a Company OS address", params);
      const companyId = client.requireCompanyId(params.company_id);
      return client.post(`/api/company/companies/${encode(companyId)}/instance/send`, {
        to: params.to,
        body: params.body,
        subject: params.subject ?? null,
        idempotency_key: params.idempotency_key?.trim() || randomUUID(),
      });
    },

    company_os_instance_events: (
      params: WithCompany & { agent: string; limit?: number; before?: string },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/instance/agents/${encode(params.agent)}/events`,
        {
          query: { limit: params.limit, before: params.before },
        },
      );
    },

    company_os_instance_journal: (
      params: WithCompany & { agent: string; limit?: number; before?: string },
    ) => {
      const companyId = client.requireCompanyId(params.company_id);
      return client.get(
        `/api/company/companies/${encode(companyId)}/instance/agents/${encode(params.agent)}/journal`,
        {
          query: { limit: params.limit, before: params.before },
        },
      );
    },
  };
}

export type CompanyOsToolHandlers = ReturnType<typeof createCompanyOsToolHandlers>;
