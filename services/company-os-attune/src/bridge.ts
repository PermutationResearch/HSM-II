/**
 * Read-only Company OS data bridge.
 *
 * The injected renderer code never holds a credential. Instead the sidecar installs a CDP
 * binding; the page calls it with a query name, and the sidecar decides whether to answer.
 * Every answerable query is enumerated here as a fixed path template — the page supplies
 * values for placeholders, never a path, so a compromised renderer cannot reach an
 * arbitrary route.
 *
 * Mutations are deliberately absent. Company OS mutations must go through the governed
 * MCP surface (identify -> understand -> govern -> simulate -> authorize -> execute ->
 * verify -> record), which an injected UI cannot honour.
 */

export const BRIDGE_BINDING_NAME = "__companyOsAttuneBridge";

export interface BridgeConfig {
  apiBase: string;
  bearerToken?: string;
  principalToken?: string;
  principalCompanyId?: string;
  defaultCompanyId?: string;
  timeoutMs?: number;
}

type QuerySpec = {
  /** Path template; `:name` segments are filled from caller-supplied params. */
  path: string;
  /** Query-string parameters the caller may set, with their coercion. */
  search?: Record<string, "string" | "number">;
};

/** The complete set of reads an attunement may perform. Additive changes only. */
export const READ_QUERIES: Record<string, QuerySpec> = {
  health: { path: "/api/company/health" },
  companies: { path: "/api/company/companies" },
  company: { path: "/api/company/companies/:companyId" },
  dashboard: { path: "/api/company/companies/:companyId/dashboard" },
  tasks: {
    path: "/api/company/companies/:companyId/tasks",
    search: { state: "string", agent: "string", limit: "number", offset: "number" },
  },
  task_events: {
    path: "/api/company/companies/:companyId/tasks/:taskId/events",
    search: { limit: "number" },
  },
  agent_runs: {
    path: "/api/company/companies/:companyId/agent-runs",
    search: { state: "string", limit: "number", offset: "number" },
  },
  agent_run: { path: "/api/company/companies/:companyId/agent-runs/:runId" },
  run_events: {
    path: "/api/company/companies/:companyId/agent-runs/:runId/execution-events",
    search: { limit: "number" },
  },
  projection_health: { path: "/api/company/companies/:companyId/flywheel/projection-health" },
};

export interface BridgeRequest {
  /** Correlates the response back to the page-side promise. */
  callId: string;
  query: string;
  params?: Record<string, unknown>;
}

export type BridgeResponse =
  | { callId: string; ok: true; data: unknown }
  | { callId: string; ok: false; error: string };

const SAFE_PARAM = /^[A-Za-z0-9_.:-]{1,128}$/;
/**
 * A value made only of dots is a path segment, not a value. `encodeURIComponent` leaves `.`
 * untouched, so a bare `..` survives substitution and `new URL()` then normalizes the template's
 * own fixed segments away — turning e.g. `/companies/../tasks/:taskId/events` into
 * `/tasks/:taskId/events`, a real route with no company scoping. Rejecting dot-only values closes
 * that; `assertPathUnchanged` below is the belt-and-braces check that no future encoding gap
 * reopens it.
 */
const DOT_SEGMENT = /^\.+$/;

function resolvePath(spec: QuerySpec, params: Record<string, unknown>, defaultCompanyId?: string): string {
  return spec.path.replace(/:([A-Za-z]+)/g, (_match, name: string) => {
    const raw = params[name] ?? (name === "companyId" ? defaultCompanyId : undefined);
    if (raw === undefined || raw === null || raw === "") {
      throw new Error(`query parameter "${name}" is required`);
    }
    const value = String(raw);
    if (!SAFE_PARAM.test(value) || DOT_SEGMENT.test(value)) {
      throw new Error(`query parameter "${name}" has an unsupported value`);
    }
    return encodeURIComponent(value);
  });
}

/**
 * The allowlist only means anything if the URL we actually fetch still has the path we built.
 * URL parsing normalizes dot segments and some encodings, so compare after construction: if the
 * resolved pathname differs from the substituted template, the request escapes its query spec
 * and must not be sent — with the bearer attached, it would reach an unintended route.
 */
function assertPathUnchanged(url: URL, expectedPath: string, apiBasePath: string): void {
  const expected = `${apiBasePath}${expectedPath}`.replace(/\/{2,}/g, "/");
  if (url.pathname !== expected) {
    throw new Error(
      `resolved path "${url.pathname}" does not match its query template "${expected}" — refusing to send`,
    );
  }
}

function resolveSearch(spec: QuerySpec, params: Record<string, unknown>): URLSearchParams {
  const search = new URLSearchParams();
  for (const [key, kind] of Object.entries(spec.search ?? {})) {
    const raw = params[key];
    if (raw === undefined || raw === null || raw === "") continue;
    if (kind === "number") {
      const numeric = Number(raw);
      if (!Number.isFinite(numeric)) throw new Error(`query parameter "${key}" must be a number`);
      search.set(key, String(Math.trunc(numeric)));
      continue;
    }
    const value = String(raw);
    if (!SAFE_PARAM.test(value)) throw new Error(`query parameter "${key}" has an unsupported value`);
    search.set(key, value);
  }
  return search;
}

export class CompanyOsReadBridge {
  private readonly apiBase: string;
  private readonly apiOrigin: string;
  private readonly timeoutMs: number;

  constructor(
    private readonly config: BridgeConfig,
    private readonly fetchImpl: typeof fetch = fetch,
  ) {
    this.apiBase = config.apiBase.replace(/\/+$/, "");
    this.apiOrigin = new URL(this.apiBase).origin;
    this.timeoutMs = config.timeoutMs ?? 15_000;
  }

  get queryNames(): string[] {
    return Object.keys(READ_QUERIES);
  }

  async handle(request: BridgeRequest): Promise<BridgeResponse> {
    try {
      const data = await this.read(request.query, request.params ?? {});
      return { callId: request.callId, ok: true, data };
    } catch (error) {
      return {
        callId: request.callId,
        ok: false,
        error: error instanceof Error ? error.message : String(error),
      };
    }
  }

  async read(query: string, params: Record<string, unknown> = {}): Promise<unknown> {
    const spec = Object.prototype.hasOwnProperty.call(READ_QUERIES, query)
      ? READ_QUERIES[query]
      : undefined;
    if (!spec) {
      throw new Error(`unknown query "${query}". Allowed: ${this.queryNames.join(", ")}`);
    }
    const path = resolvePath(spec, params, this.config.defaultCompanyId);
    const search = resolveSearch(spec, params);
    const url = new URL(`${this.apiBase}${path}`);
    url.search = search.toString();
    assertPathUnchanged(url, path, new URL(this.apiBase).pathname);

    const headers = new Headers({ Accept: "application/json" });
    if (this.config.bearerToken) headers.set("Authorization", `Bearer ${this.config.bearerToken}`);
    // Mirror the MCP client's constraint: the principal credential is only ever attached to
    // the configured origin, under /api/company/, for the company it was scoped to.
    const companyId = String(params.companyId ?? this.config.defaultCompanyId ?? "");
    if (
      this.config.principalToken &&
      this.config.principalCompanyId &&
      url.origin === this.apiOrigin &&
      url.pathname.startsWith("/api/company/") &&
      companyId === this.config.principalCompanyId
    ) {
      headers.set("x-hsm-principal-token", this.config.principalToken);
      headers.set("x-hsm-principal-company-id", this.config.principalCompanyId);
    }

    const response = await this.fetchImpl(url, {
      method: "GET",
      headers,
      redirect: "error",
      signal: AbortSignal.timeout(this.timeoutMs),
    });
    const text = await response.text();
    if (!response.ok) {
      throw new Error(`Company OS read "${query}" failed — HTTP ${response.status}: ${text.slice(0, 300)}`);
    }
    try {
      return JSON.parse(text);
    } catch {
      return { warning: "response body was not valid JSON", body: text.slice(0, 2_000) };
    }
  }
}
