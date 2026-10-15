import { env } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { type AssistantMessage, fauxAssistantMessage, type FauxResponseFactory, type TranscriptContext } from "@earendil-works/pi-ai";
import { vi } from "vitest";
import type { PiAgent, Result } from "../src/agent.ts";

export const COMPANY_ID = "11111111-1111-4111-8111-111111111111";
export const RUN_ID = "22222222-2222-4222-8222-222222222222";
export const GRANT = { company_id: COMPANY_ID, run_id: RUN_ID, payload: "signed-grant-payload-secret", signature: "s".repeat(86) };

export function agentStub(name = `agent-${crypto.randomUUID().slice(0, 8)}`) {
  return { name, stub: env.PI_AGENT.get(env.PI_AGENT.idFromName(name)) };
}

type Methods = "chat" | "status" | "view" | "zoom" | "log" | "bindRun" | "setWorldSteward" | "listSelfUpdates" | "getSelfUpdate" | "activateSelfUpdate" | "rollbackSelfUpdate";
type Value<M extends Methods> = Awaited<ReturnType<PiAgent[M]>> extends Result<infer T> ? T : never;

/** Call an agent RPC method and return its ok value (throws on an error result). */
export async function call<M extends Methods>(stub: DurableObjectStub<PiAgent>, method: M, ...args: Parameters<PiAgent[M]>): Promise<Value<M>> {
  const methods = stub as unknown as Record<M, (...rest: Parameters<PiAgent[M]>) => Promise<unknown>>;
  const result = release(await methods[method](...args)) as Result<Value<M>>;
  if (!result.ok) throw new Error(`expected ok from ${method}, got ${result.status}: ${result.error}`);
  return result.value;
}

/**
 * Copy an RPC result and dispose the original, so the test holds no reference
 * that would keep the Durable Object from being evicted.
 */
export function release<T>(result: T): T {
  const copy = JSON.parse(JSON.stringify(result)) as T;
  (result as { [Symbol.dispose]?: () => void })[Symbol.dispose]?.();
  return copy;
}

/** Wait until `check` passes (background alarms run on their own schedule). */
export async function eventually<T>(read: () => Promise<T>, check: (value: T) => boolean, timeoutMs = 20_000): Promise<T> {
  const until = Date.now() + timeoutMs;
  for (;;) {
    const value = await read();
    if (check(value) || Date.now() > until) return value;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

function lastUserText(context: TranscriptContext): string {
  for (let i = context.messages.length - 1; i >= 0; i--) {
    const message = context.messages[i]!;
    if (message.role === "user") {
      return typeof message.content === "string" ? message.content : message.content.map((part) => ("text" in part ? part.text : "")).join("");
    }
  }
  return "";
}

/** Deterministic compactor model: a short line naming what it summarizes. */
export const compactorReply: FauxResponseFactory = (context) => {
  const prompt = lastUserText(context);
  const body = prompt.slice(prompt.lastIndexOf("bytes:\n") + 7);
  if (prompt.includes("Merge these two lines")) {
    const [a = "", b = ""] = body.split("\n");
    return fauxAssistantMessage(`merged(${a.slice(0, 40)} / ${b.slice(0, 40)})`);
  }
  return fauxAssistantMessage(`summary(${body.slice(0, 60)})`);
};

/** Script the agent and compactor models of one Durable Object. */
export async function scriptModels(
  stub: DurableObjectStub<PiAgent>,
  agent: (AssistantMessage | FauxResponseFactory)[],
  compactor: FauxResponseFactory = compactorReply,
): Promise<void> {
  await runInDurableObject(stub, async (instance: PiAgent) => {
    const runtime = await instance.runtime();
    runtime.plane.faux!.setResponses(agent);
    runtime.plane.fauxCompactor!.setResponses(Array.from({ length: 400 }, () => compactor));
  });
}

export type WorldEventRecord = {
  id: string;
  kind: string;
  name: string;
  version_id: string | null;
  actor: string;
  actor_kind: string;
  payload: Record<string, unknown>;
  created_at: string;
};

export type Recorded = { method: string; path: string; query: string; headers: Record<string, string>; body: unknown };

/**
 * Fake Company OS: the capability-action authorize/settle contract, the
 * native-action approval doorbell (pending -> human decision -> one-shot
 * grant), and catalog tool routes.
 */
export class FakeCompanyOs {
  readonly requests: Recorded[] = [];
  /** Decision for kind "mcp" actions. */
  mcpDecision: "allow" | "require_approval" | "deny" = "allow";
  /** When true, file_write actions are allowed without any approval (a misconfigured policy). */
  allowWritesWithoutApproval = false;
  toolStatus = 200;
  /** The grant the fake accepts; tests with a decodable payload set it. */
  grant: { payload: string; signature: string } = GRANT;
  /** Living-world ledger, oldest first (the route answers newest first, like Company OS). */
  readonly worldEvents: WorldEventRecord[] = [];
  /** HTTP status of POST .../world/definitions: 201 accepts the proposal, 422 fails its checks. */
  worldProposeStatus: 201 | 422 = 201;
  /** HTTP status of GET .../world/events, to simulate an outage. */
  worldEventsStatus = 200;
  private readonly approvals = new Map<string, { id: string; status: "pending" | "approved" | "rejected" | "consumed" }>();
  private readonly actions = new Map<string, { digest: string }>();
  readonly settled: { actionId: string; outcome: string; result_digest: string }[] = [];

  install(): void {
    vi.spyOn(globalThis, "fetch").mockImplementation((input, init) => this.handle(new Request(input as RequestInfo, init)));
  }

  decide(approvalId: string, decision: "approve" | "reject"): void {
    for (const approval of this.approvals.values()) {
      if (approval.id === approvalId) {
        approval.status = decision === "approve" ? "approved" : "rejected";
        return;
      }
    }
    throw new Error(`no approval ${approvalId}`);
  }

  pendingApprovals(): string[] {
    return [...this.approvals.values()].filter((a) => a.status === "pending").map((a) => a.id);
  }

  private async handle(request: Request): Promise<Response> {
    const url = new URL(request.url);
    if (url.origin !== "https://companyos.test") return new Response("unexpected outbound request", { status: 599 });
    const headers: Record<string, string> = {};
    request.headers.forEach((value, key) => {
      headers[key] = value;
    });
    const text = await request.text();
    const body = text ? JSON.parse(text) : undefined;
    this.requests.push({ method: request.method, path: url.pathname, query: url.search, headers, body });
    const root = `/api/company/companies/${COMPANY_ID}/agent-runs/${RUN_ID}/capability-actions`;
    if (headers["x-hsm-run-capability-grant"] !== this.grant.payload || headers["x-hsm-run-capability-signature"] !== this.grant.signature) {
      return Response.json({ error: "run_capability_invalid" }, { status: 401 });
    }
    if (url.pathname === `${root}/authorize`) return this.authorize(body);
    const settle = new RegExp(`^${root}/([0-9a-f-]+)/settle$`).exec(url.pathname);
    if (settle) {
      const action = this.actions.get(settle[1]!);
      if (!action || action.digest !== body.binding_digest) return Response.json({ error: "binding mismatch" }, { status: 409 });
      this.settled.push({ actionId: settle[1]!, outcome: body.outcome, result_digest: body.result_digest });
      return Response.json({ settled: true });
    }
    const tools = `/api/company/companies/${COMPANY_ID}/tools/`;
    if (url.pathname.startsWith(tools)) {
      if (!headers["x-hsm-run-action-id"] || !this.actions.has(headers["x-hsm-run-action-id"])) {
        return Response.json({ error: "route call is not bound to an allowed action" }, { status: 403 });
      }
      if (this.toolStatus !== 200) return Response.json({ error: "tool failed" }, { status: this.toolStatus });
      return Response.json({ route: url.pathname.slice(tools.length), echo: body ?? null });
    }
    const world = `/api/company/companies/${COMPANY_ID}/world`;
    if (url.pathname === world || url.pathname.startsWith(`${world}/`)) {
      if (!headers["x-hsm-run-action-id"] || !this.actions.has(headers["x-hsm-run-action-id"])) {
        return Response.json({ error: "route call is not bound to an allowed action" }, { status: 403 });
      }
      return this.world(request.method, url.pathname.slice(world.length), url.searchParams, body);
    }
    return Response.json({ error: "not found" }, { status: 404 });
  }

  /** Record a world ledger event; `at` is the event's created_at. */
  addWorldEvent(kind: string, name: string, payload: Record<string, unknown> = {}, at: Date = new Date(), extra: Partial<WorldEventRecord> = {}): WorldEventRecord {
    const event: WorldEventRecord = {
      id: crypto.randomUUID(),
      kind,
      name,
      version_id: null,
      actor: "alice",
      actor_kind: "human",
      payload,
      created_at: at.toISOString(),
      ...extra,
    };
    this.worldEvents.push(event);
    return event;
  }

  private world(method: string, path: string, query: URLSearchParams, body: unknown): Response {
    if (method === "GET" && path === "") return Response.json({ definitions: [{ name: "invoice-total" }], pending_review: 1, state: {} });
    if (method === "GET" && path === "/guide") return Response.json({ guide: "THE LANGUAGE GUIDE", builtins: ["+", "/"] });
    if (method === "GET" && path === "/definitions") return Response.json({ versions: [{ name: query.get("name"), version: 1 }] });
    if (method === "GET" && /^\/repairs\/[^/]+\/context$/.test(path)) return Response.json({ contexts: [{ source_event_id: "failure-1", context: { args: [10, 0], state: { "safe/a": 1 }, now_ms: 123, heads: [{ name: "ratio", source: "(defn ratio [a b] (/ a b))" }] } }] });
    if (method === "GET" && path === "/projection") {
      if (this.worldEventsStatus !== 200) return Response.json({ error: "world unavailable" }, { status: this.worldEventsStatus });
      const after = Number(query.get("after") ?? 0);
      const limit = Number(query.get("limit") ?? 100);
      const entries = this.worldEvents.map((event, index) => ({ ...event, sequence: index + 1 })).filter((event) => event.sequence > after).slice(0, limit);
      const cursor = entries.at(-1)?.sequence ?? after;
      return Response.json({ entries, cursor, has_more: cursor < this.worldEvents.length, gap: false });
    }
    if (method === "GET" && path === "/events") {
      if (this.worldEventsStatus !== 200) return Response.json({ error: "world unavailable" }, { status: this.worldEventsStatus });
      const name = query.get("name");
      const limit = Number(query.get("limit") ?? 50);
      const events = this.worldEvents.filter((event) => !name || event.name === name).reverse().slice(0, limit);
      return Response.json({ events });
    }
    if (method === "POST" && path === "/definitions") {
      if (this.worldProposeStatus === 422) return Response.json({ check_report: { ok: false, issues: [{ code: "example_failed", message: "example 0 expected 5, got 4" }] } }, { status: 422 });
      return Response.json({ version: { id: crypto.randomUUID(), version: 2, status: "proposed" }, check_report: { ok: true, issues: [] } }, { status: 201 });
    }
    if (method === "POST" && path === "/calls") {
      return Response.json({ name: (body as { name?: string }).name ?? null, version_id: "v-1", event_id: "e-1", outcome: { ok: true, value: 42, writes: [], fuel_used: 10, effect: "pure" } });
    }
    return Response.json({ error: "not found" }, { status: 404 });
  }

  private authorize(body: { action_id: string; kind: string; tool_name: string; targets: string[]; command: string }): Response {
    const digest = `binding-${body.action_id}`;
    const allow = (extra: Record<string, unknown> = {}) => {
      this.actions.set(body.action_id, { digest });
      return Response.json({ action_id: body.action_id, decision: "allow", binding_digest: digest, receipt_event_id: `receipt-${body.action_id}`, ...extra });
    };
    if (body.kind === "mcp") {
      if (this.mcpDecision === "allow") return allow();
      if (this.mcpDecision === "deny") return Response.json({ action_id: body.action_id, decision: "deny", reason: "outside the signed tool ceiling", receipt_event_id: "receipt-deny" }, { status: 403 });
      return this.doorbell(body, digest);
    }
    if (this.allowWritesWithoutApproval) return allow();
    const key = JSON.stringify([body.kind, body.tool_name, body.targets, body.command]);
    const approval = this.approvals.get(key);
    if (approval?.status === "approved") {
      approval.status = "consumed";
      return allow({ approval_request_id: approval.id, one_shot: true });
    }
    if (approval?.status === "rejected") {
      return Response.json({ action_id: body.action_id, decision: "deny", reason: "a human rejected this action", approval_request_id: approval.id, receipt_event_id: "receipt-rejected" }, { status: 403 });
    }
    return this.doorbell(body, digest);
  }

  private doorbell(body: { action_id: string; kind: string; tool_name: string; targets: string[]; command: string }, digest: string): Response {
    const key = JSON.stringify([body.kind, body.tool_name, body.targets, body.command]);
    let approval = this.approvals.get(key);
    if (!approval || approval.status === "consumed") {
      approval = { id: crypto.randomUUID(), status: "pending" };
      this.approvals.set(key, approval);
    }
    return Response.json(
      {
        action_id: body.action_id,
        decision: "require_approval",
        binding_digest: digest,
        reason: "a human must approve",
        receipt_event_id: `receipt-requested-${body.action_id}`,
        approval_request_id: approval.id,
        approval: { decide_path: `/api/company/companies/${COMPANY_ID}/native-action-approvals/${approval.id}/decision` },
      },
      { status: 202 },
    );
  }
}
