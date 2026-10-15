// Company OS as the governance plane. Every effect this agent takes through
// Company OS is authorized online against the signed run grant, executed only
// on "allow", and settled with a result digest, so Company OS holds a receipt
// for it (services/company-os-mcp-server/src/governed-mcp-call.ts is the same
// contract on the Node side). The grant lives only in this Durable Object's
// storage; it is never shown to the model or passed to dynamic workers.

export const ACTION_SCHEMA = "hsm.company_os.run_capability_action.v1";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const SIGNATURE = /^[A-Za-z0-9_-]{86}$/;
const REQUEST_TIMEOUT_MS = 15_000;

export type RunBinding = {
  readonly company_id: string;
  readonly run_id: string;
  readonly payload: string;
  readonly signature: string;
};

export type ActionIntent = {
  readonly kind: "mcp" | "file_write";
  readonly tool_name: string;
  readonly targets: readonly string[];
  readonly command: string;
  readonly risk_score: number;
};

export type Authorization =
  | { readonly decision: "allow"; readonly actionId: string; readonly bindingDigest: string; readonly receiptEventId?: string; readonly approvalRequestId?: string; readonly oneShot: boolean; readonly reason?: string }
  | { readonly decision: "require_approval"; readonly actionId: string; readonly approvalRequestId: string; readonly receiptEventId?: string; readonly decidePath?: string; readonly reason?: string }
  | { readonly decision: "deny"; readonly actionId: string; readonly reason: string; readonly receiptEventId?: string; readonly approvalRequestId?: string };

/**
 * The HTTP transport scope Company OS requires for every route outside the
 * signed task floor (src/company_os/run_capability_actions/mcp_transport.rs).
 * A human one-shot approval never adds it.
 */
export const TOOLS_SCOPE = "company_os:tools";
const TASKS_SCOPE = "company_os:tasks";
/** Tools the host admits on the task floor scope (the Worker's subset of that floor). */
const TASK_FLOOR_TOOLS: ReadonlySet<string> = new Set(["company_os_describe_tool"]);

/** The parts of the signed grant claims that decide which tools can run. */
export type GrantView = {
  readonly scopes: ReadonlySet<string>;
  readonly mcpTools: ReadonlySet<string>;
  readonly riskCeiling: number;
};

/**
 * How the host treats one tool call under a grant:
 * - "signed": inside the signed tool ceiling, risk ceiling and transport scope;
 * - "approval_only": the transport scope admits the route, but the tool or its
 *   risk is outside the signed ceiling, so each call needs a separate human's
 *   one-shot approval;
 * - "none": the host refuses the route call even after an approval.
 */
export type GrantAccess = "signed" | "approval_only" | "none";

/** `company_os_world_*` and `company_world_*` name one capability (run-capability `canonical_world_tool_name`). */
function canonicalTool(name: string): string {
  return name.startsWith("company_os_world_") ? `company_world_${name.slice("company_os_world_".length)}` : name;
}

/** Signed grant claims (base64url JSON); undefined when the payload does not decode. */
function decodeClaims(payload: string): Record<string, unknown> | undefined {
  try {
    const base64 = payload.replace(/-/g, "+").replace(/_/g, "/");
    const bytes = Uint8Array.from(atob(base64.padEnd(Math.ceil(base64.length / 4) * 4, "=")), (char) => char.charCodeAt(0));
    const claims = JSON.parse(new TextDecoder().decode(bytes)) as unknown;
    return claims && typeof claims === "object" && !Array.isArray(claims) ? (claims as Record<string, unknown>) : undefined;
  } catch {
    return undefined;
  }
}

export function decodeGrant(payload: string): GrantView | undefined {
  const claims = decodeClaims(payload);
  if (!claims || !Array.isArray(claims.scopes) || !Array.isArray(claims.mcp_tools) || typeof claims.risk_ceiling !== "number") return undefined;
  const strings = (values: unknown[]) => values.filter((value): value is string => typeof value === "string");
  return {
    scopes: new Set(strings(claims.scopes)),
    mcpTools: new Set(strings(claims.mcp_tools).map(canonicalTool)),
    riskCeiling: claims.risk_ceiling,
  };
}

/** Mirror of the host's authorize ceiling plus its bound-route transport check. */
export function grantAccess(grant: GrantView, toolName: string, risk: number): GrantAccess {
  const scope = TASK_FLOOR_TOOLS.has(toolName) ? TASKS_SCOPE : TOOLS_SCOPE;
  if (!grant.scopes.has(scope)) return "none";
  return grant.mcpTools.has(canonicalTool(toolName)) && risk <= grant.riskCeiling ? "signed" : "approval_only";
}

export class GovernanceError extends Error {
  constructor(
    message: string,
    readonly status = 409,
  ) {
    super(message);
  }
}

export function validateRunBinding(value: unknown): RunBinding {
  const binding = value as Partial<RunBinding> | null;
  if (
    !binding ||
    typeof binding.company_id !== "string" ||
    !UUID.test(binding.company_id) ||
    typeof binding.run_id !== "string" ||
    !UUID.test(binding.run_id) ||
    typeof binding.payload !== "string" ||
    binding.payload.length === 0 ||
    binding.payload.length > 65_536 ||
    typeof binding.signature !== "string" ||
    !SIGNATURE.test(binding.signature)
  ) {
    throw new GovernanceError("run binding needs company_id and run_id UUIDs, a grant payload and an 86-character signature", 400);
  }
  return {
    company_id: binding.company_id.toLowerCase(),
    run_id: binding.run_id.toLowerCase(),
    payload: binding.payload,
    signature: binding.signature,
  };
}

export /** fetch with a timeout whose timer is cleared when the request settles. */
async function timedFetch(fetcher: typeof fetch, url: URL, init: RequestInit, ms: number): Promise<Response> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(new Error(`Company OS request timed out after ${ms} ms`)), ms);
  try {
    const response = await fetcher(url, { ...init, signal: controller.signal });
    const body = await response.arrayBuffer();
    return new Response(body, { status: response.status, headers: response.headers });
  } finally {
    clearTimeout(timer);
  }
}

export async function sha256Digest(value: unknown): Promise<string> {
  const text = typeof value === "string" ? value : (JSON.stringify(value) ?? "null");
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return `sha256:${[...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}

const BINDING_SCHEMA = `
CREATE TABLE IF NOT EXISTS cos_run_binding (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  company_id TEXT NOT NULL,
  run_id TEXT NOT NULL,
  payload TEXT NOT NULL,
  signature TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS cos_action_log (
  action_id TEXT PRIMARY KEY,
  tool_name TEXT NOT NULL,
  kind TEXT NOT NULL,
  decision TEXT NOT NULL,
  receipt_event_id TEXT,
  approval_request_id TEXT,
  settled_outcome TEXT,
  binding_json TEXT,
  created_at TEXT NOT NULL
);
`;

export type CompanyOsConfig = {
  readonly apiBase: string;
  readonly bearerToken?: string;
  /**
   * The agent's company principal token. Company OS admits route calls by
   * principal token; the run grant headers are an extra check on top, exactly
   * as the Node MCP client sends both. Principal-scoped routes (the living
   * world, any mutation) refuse a call without it.
   */
  readonly principalToken?: string;
  readonly fetch?: typeof fetch;
};

export class CompanyOsPlane {
  private readonly base: URL | undefined;

  constructor(
    private readonly sql: SqlStorage,
    private readonly config: CompanyOsConfig,
  ) {
    this.sql.exec(BINDING_SCHEMA);
    if (!this.sql.exec<{ name: string }>("PRAGMA table_info(cos_action_log)").toArray().some(column => column.name === "binding_json")) this.sql.exec("ALTER TABLE cos_action_log ADD COLUMN binding_json TEXT");
    const raw = config.apiBase.trim();
    if (raw) {
      const url = new URL(raw);
      if (url.protocol !== "https:" && !(url.protocol === "http:" && ["127.0.0.1", "localhost"].includes(url.hostname))) {
        throw new GovernanceError("COMPANY_OS_API_BASE must be https (or http on loopback)");
      }
      this.base = new URL(url.origin);
    }
  }

  get configured(): boolean {
    return this.base !== undefined;
  }

  /** Bind or renew the signed run grant. A renewal may not silently move to another company. */
  bind(value: unknown): RunBinding {
    const binding = validateRunBinding(value);
    const current = this.binding();
    if (current && current.company_id !== binding.company_id) {
      throw new GovernanceError("run binding company differs from the bound company; create a new agent instead");
    }
    this.sql.exec(
      `INSERT INTO cos_run_binding (singleton, company_id, run_id, payload, signature, updated_at)
       VALUES (1, ?, ?, ?, ?, ?)
       ON CONFLICT(singleton) DO UPDATE SET company_id = excluded.company_id, run_id = excluded.run_id,
         payload = excluded.payload, signature = excluded.signature, updated_at = excluded.updated_at`,
      binding.company_id,
      binding.run_id,
      binding.payload,
      binding.signature,
      new Date().toISOString(),
    );
    return binding;
  }

  binding(): RunBinding | undefined {
    const row = this.sql
      .exec<RunBinding>("SELECT company_id, run_id, payload, signature FROM cos_run_binding WHERE singleton = 1")
      .toArray()[0];
    return row ? { ...row } : undefined;
  }

  /**
   * Actor names this agent's own calls may carry in Company OS ledgers: the
   * principal in the signed grant claims (the payload is base64url JSON), the
   * run id, and `run:<run id>`, lowercased. The payload is opaque to this
   * package, so when it does not decode only the run forms are returned.
   */
  ownActors(): ReadonlySet<string> {
    const binding = this.binding();
    const actors = new Set<string>();
    if (!binding) return actors;
    actors.add(binding.run_id.toLowerCase());
    actors.add(`run:${binding.run_id.toLowerCase()}`);
    // An undecodable payload still leaves the run-id forms.
    const principal = decodeClaims(binding.payload)?.principal;
    if (typeof principal === "string" && principal.trim()) actors.add(principal.trim().toLowerCase());
    return actors;
  }

  /**
   * The bound grant's tool ceiling and scopes; undefined when nothing is bound
   * or the payload does not decode, in which case no Company OS tool runs.
   */
  grant(): GrantView | undefined {
    const binding = this.binding();
    return binding ? decodeGrant(binding.payload) : undefined;
  }

  /** Public, secret-free description of the binding. */
  describe(): { configured: boolean; company_id?: string; run_id?: string } {
    const binding = this.binding();
    return { configured: this.configured, company_id: binding?.company_id, run_id: binding?.run_id };
  }

  private requireReady(): { base: URL; binding: RunBinding } {
    if (!this.base) throw new GovernanceError("Company OS is not configured for this agent (COMPANY_OS_API_BASE)");
    const binding = this.binding();
    if (!binding) throw new GovernanceError("no Company OS run grant is bound to this agent");
    return { base: this.base, binding };
  }

  private async post(path: string, binding: RunBinding, body: unknown, extraHeaders: Record<string, string> = {}): Promise<{ status: number; value: Record<string, unknown> }> {
    const { base } = this.requireReady();
    const url = new URL(path, base);
    if (url.origin !== base.origin) throw new GovernanceError("Company OS request left the configured origin");
    const response = await timedFetch(
      this.config.fetch ?? fetch,
      url,
      {
        method: "POST",
        redirect: "manual",
        headers: {
          "content-type": "application/json",
          accept: "application/json",
          "x-hsm-run-capability-grant": binding.payload,
          "x-hsm-run-capability-signature": binding.signature,
          ...extraHeaders,
        },
        body: JSON.stringify(body),
      },
      REQUEST_TIMEOUT_MS,
    );
    let value: unknown;
    try {
      value = await response.json();
    } catch {
      throw new GovernanceError(`Company OS returned a non-JSON response (HTTP ${response.status})`);
    }
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      throw new GovernanceError(`Company OS returned an invalid response (HTTP ${response.status})`);
    }
    return { status: response.status, value: value as Record<string, unknown> };
  }

  private actionsRoot(binding: RunBinding): string {
    return `/api/company/companies/${binding.company_id}/agent-runs/${binding.run_id}/capability-actions`;
  }

  async authorize(intent: ActionIntent): Promise<Authorization> {
    const { binding } = this.requireReady();
    const actionId = crypto.randomUUID();
    const { status, value } = await this.post(`${this.actionsRoot(binding)}/authorize`, binding, {
      schema: ACTION_SCHEMA,
      action_id: actionId,
      grant_payload: binding.payload,
      grant_signature: binding.signature,
      kind: intent.kind,
      tool_name: intent.tool_name,
      targets: intent.targets,
      command: intent.command,
      risk_score: intent.risk_score,
    });
    const text = (key: string) => (typeof value[key] === "string" ? (value[key] as string) : undefined);
    const decision = value.decision;
    let result: Authorization;
    if (status === 200 && decision === "allow" && text("binding_digest")) {
      result = {
        decision: "allow",
        actionId,
        bindingDigest: text("binding_digest")!,
        receiptEventId: text("receipt_event_id"),
        approvalRequestId: text("approval_request_id"),
        oneShot: value.one_shot === true,
        reason: text("reason"),
      };
    } else if (
      (status === 202 && decision === "require_approval" && text("approval_request_id")) ||
      // A ceiling denial of a bounded action kind arms the host's one-shot
      // doorbell: 200 "deny" with an approval request and its decide path. A
      // separate human can approve this exact action once, so it is a pause,
      // not a refusal (run_capability_actions.rs, upsert_pending_doorbell).
      (status === 200 && decision === "deny" && text("approval_request_id") &&
        typeof (value.approval as { decide_path?: unknown } | undefined)?.decide_path === "string")
    ) {
      const approval = value.approval as { decide_path?: unknown } | undefined;
      result = {
        decision: "require_approval",
        actionId,
        approvalRequestId: text("approval_request_id")!,
        receiptEventId: text("receipt_event_id"),
        decidePath: typeof approval?.decide_path === "string" ? approval.decide_path : undefined,
        reason: text("reason"),
      };
    } else {
      // Anything that is not an explicit allow or approval request refuses.
      result = {
        decision: "deny",
        actionId,
        reason: text("reason") ?? text("error") ?? `HTTP ${status}`,
        receiptEventId: text("receipt_event_id"),
        approvalRequestId: text("approval_request_id"),
      };
    }
    this.sql.exec(
      `INSERT INTO cos_action_log (action_id, tool_name, kind, decision, receipt_event_id, approval_request_id, created_at, binding_json)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
      actionId,
      intent.tool_name,
      intent.kind,
      result.decision,
      result.receiptEventId ?? null,
      "approvalRequestId" in result ? (result.approvalRequestId ?? null) : null,
      new Date().toISOString(),
      JSON.stringify(binding),
    );
    return result;
  }

  async settle(authorization: Extract<Authorization, { decision: "allow" }>, outcome: "success" | "error", result: unknown): Promise<void> {
    const binding = this.actionBinding(authorization.actionId);
    const { status, value } = await this.post(`${this.actionsRoot(binding)}/${authorization.actionId}/settle`, binding, {
      schema: ACTION_SCHEMA,
      grant_payload: binding.payload,
      grant_signature: binding.signature,
      binding_digest: authorization.bindingDigest,
      outcome,
      result_digest: await sha256Digest(result),
    });
    if (status !== 200 || value.settled !== true) {
      throw new GovernanceError(`Company OS could not settle the receipt for action ${authorization.actionId}`);
    }
    this.sql.exec("UPDATE cos_action_log SET settled_outcome = ? WHERE action_id = ?", outcome, authorization.actionId);
  }

  /**
   * Authorize, run only on allow, then settle. `require_approval` and `deny`
   * never run the effect.
   */
  async governed<T>(intent: ActionIntent, run: (authorization: Extract<Authorization, { decision: "allow" }>) => Promise<T>): Promise<
    | { readonly status: "done"; readonly value: T; readonly authorization: Extract<Authorization, { decision: "allow" }> }
    | { readonly status: "require_approval" | "deny"; readonly authorization: Exclude<Authorization, { decision: "allow" }> }
  > {
    const authorization = await this.authorize(intent);
    if (authorization.decision !== "allow") return { status: authorization.decision, authorization };
    let value: T;
    try {
      value = await run(authorization);
    } catch (error) {
      await this.settle(authorization, "error", { error: String(error) });
      throw error;
    }
    await this.settle(authorization, "success", value);
    return { status: "done", value, authorization };
  }

  /**
   * A Company OS route call bound to one allowed action. The host re-checks
   * the bound action headers before the route runs.
   */
  async boundRequest(
    authorization: Extract<Authorization, { decision: "allow" }>,
    toolName: string,
    method: "GET" | "POST",
    path: string,
    body?: unknown,
  ): Promise<{ status: number; body: unknown }> {
    const { base } = this.requireReady();
    const binding = this.actionBinding(authorization.actionId);
    const url = new URL(path, base);
    if (url.origin !== base.origin) throw new GovernanceError("Company OS request left the configured origin");
    const headers: Record<string, string> = {
      accept: "application/json",
      "x-hsm-run-capability-grant": binding.payload,
      "x-hsm-run-capability-signature": binding.signature,
      "x-hsm-run-action-id": authorization.actionId,
      "x-hsm-run-tool-name": toolName,
    };
    if (this.config.bearerToken) headers.authorization = `Bearer ${this.config.bearerToken}`;
    if (this.config.principalToken) {
      headers["x-hsm-principal-token"] = this.config.principalToken;
      headers["x-hsm-principal-company-id"] = binding.company_id;
    }
    if (body !== undefined) headers["content-type"] = "application/json";
    const response = await timedFetch(
      this.config.fetch ?? fetch,
      url,
      { method, redirect: "manual", headers, body: body === undefined ? undefined : JSON.stringify(body) },
      REQUEST_TIMEOUT_MS * 4,
    );
    const text = await response.text();
    let parsed: unknown = text;
    try {
      parsed = JSON.parse(text);
    } catch {
      // keep text
    }
    return { status: response.status, body: parsed };
  }

  private actionBinding(actionId: string): RunBinding {
    const row = this.sql.exec<{ binding_json: string | null }>("SELECT binding_json FROM cos_action_log WHERE action_id = ? AND decision = 'allow'", actionId).toArray()[0];
    if (!row?.binding_json) throw new GovernanceError("authorized action has no captured grant binding");
    return validateRunBinding(JSON.parse(row.binding_json));
  }

  actions(): Record<string, unknown>[] {
    return this.sql.exec("SELECT action_id, tool_name, kind, decision, receipt_event_id, approval_request_id, settled_outcome, created_at FROM cos_action_log ORDER BY created_at, action_id").toArray();
  }
}
