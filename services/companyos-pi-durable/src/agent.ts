// One Durable Object per agent (or session): a Pi Durable harness whose
// transcript, tasks and checkpoints live in this object's SQLite, with OptChat
// memory as its context, Company OS as its tool and governance plane, and
// approval-gated self-modification.
import { DurableObject } from "cloudflare:workers";
import { withAbortSignal, BACKGROUND_CONTEXT } from "@earendil-works/chord/context";
import { type AssistantMessage, type Message, type TextContent, Type, type UserMessage } from "@earendil-works/pi-ai";
import {
  AssistantEntry,
  type Conversation,
  createRegistry,
  defineExtension,
  defineTool,
  type EntryRecord,
  type SubmissionId,
  GenerationTask,
  Harness,
  hook,
  type Registry,
  section,
  type ToolRegistration,
} from "@earendil-works/pi-durable";
import { SqliteStorage } from "@earendil-works/pi-durable/storage/sqlite";
import { ApprovalContinuation, type CallContext } from "./approval-continuation.ts";
import { agentToken, botIdentity, botKey, parseWake, verifyWake, type BotIdentity, type BotWake } from "./bot-identity.ts";
import { CompanyOsPlane, GovernanceError, grantAccess, sha256Digest, TOOLS_SCOPE, validateRunBinding } from "./company-os.ts";
import { DurableObjectSqliteDatabase } from "./do-sqlite.ts";
import { createModelPlane, type ModelPlane, summarizerFor } from "./models.ts";
import { pump } from "./optchat/compactor.ts";
import { DEFAULT_MEMORY_CONFIG, type Kind, type MemoryConfig, type Message as LogMessage, OptChatMemory, type WorldEvent } from "./optchat/memory.ts";
import { SelfUpdateError, SelfUpdates, type VersionRecord } from "./self-update.ts";

export const AGENT_NAME = /^[a-z0-9][a-z0-9._-]{0,62}$/;
const MAX_INPUT_CHARS = 100_000;
const TURN_WAIT_MS = 120_000;
const COMPACT_WAIT_MS = 60_000;
const ALARM_WORK_MS = 600_000;
/** World observer: events read per sweep and default sweep cadence. */
const WORLD_EVENTS_LIMIT = 100;
const WORLD_SWEEP_MS = 60_000;

export function viewDoc(name: string): string {
  return [
    `The view: the whole chat between ${name} and the people it works for, oldest first, inside <chat> tags, as one-line summaries. Each line is`,
    "",
    "  id+n|text   the n messages from id on, summarized (newlines shown as spaces)",
    "",
    "A summary tags each item with its kind: user (the people's words), talk (your replies), tool (your tool calls), echo (their results), note (memories from elsewhere), world (an event in the company's living world: a definition proposed, accepted or retired, a call that failed) or work (a background report). A short message is its own line, word for word. Recent lines cover one message each; the older the messages, the more a line covers. No message appears in full, not even the last ones.",
    "",
    "Navigating: zoom(id, n) opens line id+n into the two lines of n/2 messages it was made from; zoom(id, 1) gives message id in full. Zoom whenever a summary only mentions something you need, such as what your last reply said, a decision, a past attempt or where something is, before you act, guess or ask. date(id) gives the date and time of message id.",
    "",
    "You keep no memory between turns: each turn starts with the view and the new message. Summaries keep little of tool output, so say in your reply what you learned that will matter later.",
  ].join("\n");
}

const GOVERNANCE_BASE =
  "Company OS is your tool and governance plane. Company OS tools act for a company under a signed run grant; every call is authorized and receipted by Company OS. When a call needs a human approval, that call has not executed; earlier completed calls retain their receipts. Tell the person what is waiting, and call the same tool again with the same arguments after they approve. Never claim an effect that a tool result does not show.";
const GOVERNANCE_SELF_UPDATE =
  "You may propose changes to your own instructions and extension tools with self_update_propose. A proposal does nothing until a human approves it in Company OS and an operator activates it; extension code runs in a sandbox with no network and no secrets.";
const GOVERNANCE_WORLD = [
  "Repair work is coordinated by Company OS and arrives only through an admitted run. Remembered acceptance and verification can become stale: fetch the current world and repair episode authority before mutation. Observing a failure never authorizes another repair turn.",
  "The company has a living world: small checked function definitions and the data they keep. world_inspect shows what exists; world_history shows one definition's versions and events; world_propose proposes one definition with worked examples; world_call runs an accepted definition with no model involved. Before you propose anything, read the language guide: call world_inspect with include_guide set to true. A proposal that fails its checks comes back as a result listing the issues: fix them and propose again. You can never accept a definition: only a person can, in Company OS. A proposed definition does nothing until then, so say it is waiting for a person rather than claiming it works. To repair a failed call, use world_history to find the failure, then propose with repairs_version_id and repair_of_error {event_id, error, args}, with the failing arguments as an example whose expected result is the correct one.",
].join("\n");

/** The governance section, describing only the tool families this turn offers. */
export function governanceDoc(offers: { readonly selfUpdate: boolean; readonly world: boolean }): string {
  return [GOVERNANCE_BASE, ...(offers.selfUpdate ? ["", GOVERNANCE_SELF_UPDATE] : []), ...(offers.world ? ["", GOVERNANCE_WORLD] : [])].join("\n");
}

export const GOVERNANCE_DOC = governanceDoc({ selfUpdate: true, world: true });

/**
 * Risk each Company OS tool declares when it authorizes. The host compares it
 * with the grant's risk ceiling, so the tool list and the calls use one table.
 */
const COMPANY_TOOL_RISK = {
  company_os_discover_tools: 0,
  company_os_describe_tool: 0,
  company_os_call_tool: 0.7,
  company_os_world_inspect: 0,
  company_os_world_history: 0,
  company_os_world_propose: 0.5,
  company_os_world_call: 0.5,
} as const;
type CompanyToolName = keyof typeof COMPANY_TOOL_RISK;

class WorldCallApproval extends GovernanceError {
  constructor(readonly approvalRequestId: string, readonly rejected: boolean) {
    super(`World call ${rejected ? "rejected" : "awaiting approval"}: ${approvalRequestId}. That call did not execute; earlier completed calls retain their receipts.`);
  }
}

export type ChatResult =
  | { readonly status: "answered"; readonly requestId: string; readonly answer: string }
  | { readonly status: "waiting_for_approval"; readonly requestId: string; readonly approval_request_ids: readonly string[] }
  | { readonly status: "steered" | "queued" | "running" | "waiting_for_memory"; readonly requestId: string }
  | { readonly status: "unanswered"; readonly requestId: string; readonly reason: string };

/** RPC results carry an HTTP status instead of throwing, so errors keep their meaning across RPC. */
export type Result<T> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly status: number; readonly error: string };

export class RequestError extends Error {
  constructor(
    message: string,
    readonly status = 400,
  ) {
    super(message);
  }
}

async function guarded<T>(fn: () => T | Promise<T>): Promise<Result<T>> {
  try {
    return { ok: true, value: await fn() };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    if (error instanceof SelfUpdateError || error instanceof RequestError) return { ok: false, status: error.status, error: message };
    if (error instanceof GovernanceError) return { ok: false, status: error.status, error: message };
    console.error("pi agent request failed", error);
    return { ok: false, status: 500, error: message };
  }
}

type Runtime = {
  readonly plane: ModelPlane;
  readonly harness: Harness;
  readonly root: Conversation;
  readonly registry: Registry;
};

const META_SCHEMA = `
CREATE TABLE IF NOT EXISTS pi_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS pi_inbox (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  request_id TEXT NOT NULL UNIQUE,
  text TEXT NOT NULL,
  created_at TEXT NOT NULL
);
-- World steward: every call_failed event it has queued a repair turn for, so a failure is queued at most once.
CREATE TABLE IF NOT EXISTS pi_world_failures (
  event_id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  event_created_at TEXT NOT NULL,
  enqueued_at TEXT NOT NULL
);
`;

export type WorldSweep = {
  readonly status: "disabled" | "unbound" | "approval_required" | "refused" | "error" | "done";
  readonly reason?: string;
  readonly fetched: number;
  readonly projected: number;
  readonly enqueued: number;
  /** New failures left for the next sweep because of the per-sweep cap. */
  readonly deferred: number;
  /** New failures by this agent's own principal: projected, never queued (no repair loop). */
  readonly ownSkipped: number;
};

const NO_SWEEP = { fetched: 0, projected: 0, enqueued: 0, deferred: 0, ownSkipped: 0 } as const;

function clip(text: string, limit: number): string {
  return text.length > limit ? `${text.slice(0, limit)}...` : text;
}

/** The inbox turn that asks the agent to repair a failed world call. */
export function repairTurnText(event: WorldEvent): string {
  const payload = event.payload ?? {};
  const error = (payload.error ?? {}) as { kind?: unknown; message?: unknown };
  const reason = [error.kind, error.message].filter((part): part is string => typeof part === "string" && part !== "").join(": ") || "unknown error";
  const args = payload.args === undefined ? "(not recorded)" : clip(JSON.stringify(payload.args) ?? "null", 2000);
  return [
    `A world definition failed: ${event.name || "(expression)"} \u2014 ${clip(reason, 500)}. Args: ${args}.`,
    `Failed event ${event.id}${event.version_id ? `, version ${event.version_id}` : ""}.`,
    "Inspect it with world_history and propose a repair with world_propose (pass repairs_version_id and repair_of_error {event_id, error, args}); include the failing args as an example with the correct result. You cannot accept it.",
  ].join(" ");
}

function textOf(content: string | readonly { type: string }[]): string {
  if (typeof content === "string") return content;
  return content
    .filter((part): part is TextContent => part.type === "text")
    .map((part) => part.text)
    .join("");
}

/**
 * Run `fn` with a context cancelled after `ms`. The timer is cleared as soon as
 * `fn` settles, so no timer outlives the work (a pending timer keeps the
 * object from being evicted).
 */
async function withDeadline<T>(ms: number, fn: (context: ReturnType<typeof withAbortSignal>) => Promise<T>): Promise<T> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(new Error("deadline exceeded")), Math.max(1, ms));
  try {
    return await fn(withAbortSignal(controller.signal, BACKGROUND_CONTEXT));
  } finally {
    clearTimeout(timer);
  }
}

type RouteCall = { method: "GET" | "POST"; path: string; body?: unknown };
type RouteRequest = RouteCall | Record<string, RouteCall>;
type CompanyOutcome =
  | { readonly status: "done"; readonly value: unknown; readonly receipt: string }
  | { readonly status: "approval"; readonly approvalRequestId: string }
  | { readonly status: "refused"; readonly reason: string }
  | { readonly status: "unbound" };

function isRouteCall(request: RouteRequest): request is RouteCall {
  return typeof (request as RouteCall).method === "string" && typeof (request as RouteCall).path === "string";
}

function textResult(text: string, isError = false) {
  return { content: [{ type: "text" as const, text }], isError };
}

export class PiAgent extends DurableObject<Env> {
  readonly memory: OptChatMemory;
  readonly companyOs: CompanyOsPlane;
  readonly selfUpdates: SelfUpdates;
  private readonly approvalContinuation: ApprovalContinuation;
  private runtimePromise: Promise<Runtime> | undefined;
  private turnTail: Promise<unknown> = Promise.resolve();
  private worldSweepTail: Promise<unknown> = Promise.resolve();
  private turnActive = false;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const sql = ctx.storage.sql;
    sql.exec(META_SCHEMA);
    this.approvalContinuation = new ApprovalContinuation(sql);
    this.memory = new OptChatMemory(sql, PiAgent.memoryConfig(env), () => new Date(), (fn) => ctx.storage.transactionSync(fn));
    const owner = this;
    this.companyOs = new CompanyOsPlane(sql, { apiBase: env.COMPANY_OS_API_BASE ?? "", bearerToken: env.COMPANY_OS_BEARER_TOKEN,
      get principalToken() {
        const pinned = owner.meta("bot_identity");
        return pinned ? agentToken(env, JSON.parse(pinned) as BotIdentity) : env.COMPANY_OS_PRINCIPAL_TOKEN;
      },
    });
    sql.exec(`CREATE TABLE IF NOT EXISTS pi_bot_runs (
      run_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, prompt_digest TEXT NOT NULL,
      submission_id TEXT, result_json TEXT NOT NULL, terminal INTEGER NOT NULL DEFAULT 0, binding_json TEXT
    )`);
    if (!sql.exec<{ name: string }>("PRAGMA table_info(pi_bot_runs)").toArray().some(column => column.name === "binding_json")) sql.exec("ALTER TABLE pi_bot_runs ADD COLUMN binding_json TEXT");
    const previousBinding = this.companyOs.binding();
    if (previousBinding) sql.exec("UPDATE pi_bot_runs SET binding_json = ? WHERE run_id = ? AND binding_json IS NULL", JSON.stringify(previousBinding), previousBinding.run_id);
    this.selfUpdates = new SelfUpdates(
      sql,
      (fn) => ctx.storage.transactionSync(fn),
      env.LOADER,
      this.companyOs,
      () => this.agentName(),
    );
  }

  private static memoryConfig(env: Env): MemoryConfig {
    const number = (value: string | undefined, fallback: number) => {
      const parsed = Number(value);
      return value !== undefined && value !== "" && Number.isFinite(parsed) && parsed > 0 ? parsed : fallback;
    };
    return {
      ...DEFAULT_MEMORY_CONFIG,
      node: number(env.OPTCHAT_NODE_BYTES, DEFAULT_MEMORY_CONFIG.node),
      view: number(env.OPTCHAT_VIEW_BYTES, DEFAULT_MEMORY_CONFIG.view),
    };
  }

  // ---------------------------------------------------------------- identity

  private meta(key: string): string | undefined {
    return this.ctx.storage.sql.exec<{ value: string }>("SELECT value FROM pi_meta WHERE key = ?", key).toArray()[0]?.value;
  }

  private setMeta(key: string, value: string): void {
    this.ctx.storage.sql.exec(
      "INSERT INTO pi_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
      key,
      value,
    );
  }

  private agentName(): string {
    const name = this.meta("agent_name");
    if (!name) throw new Error("agent name is not set");
    return name;
  }

  /** Every entry point names the agent; the first one fixes it for this object. */
  private identify(agent: string): void {
    if (!AGENT_NAME.test(agent)) throw new RequestError("invalid agent name");
    const current = this.meta("agent_name");
    if (current === undefined) this.setMeta("agent_name", agent);
    else if (current !== agent) throw new RequestError("agent name does not match this Durable Object", 409);
  }

  private displayName(): string {
    return this.env.AGENT_NAME?.trim() || "Pi";
  }

  // ---------------------------------------------------------------- runtime

  /** Open the Pi Durable harness over this object's SQLite (once per instance). */
  runtime(resume = true): Promise<Runtime> {
    this.runtimePromise ??= this.openRuntime().catch((error: unknown) => {
      this.runtimePromise = undefined;
      throw error;
    });
    return resume ? this.runtimePromise.then(runtime => { runtime.harness.resume(); return runtime; }) : this.runtimePromise;
  }

  private async openRuntime(): Promise<Runtime> {
    const plane = createModelPlane(this.env as unknown as Record<string, unknown>);
    const storage = await SqliteStorage.open(new DurableObjectSqliteDatabase(this.ctx.storage));
    const registry = createRegistry();
    registry.install(this.coreExtension());
    registry.install(this.selfExtension(this.meta("agent_name") ? await this.selfUpdates.activeChecked() : this.selfUpdates.active()));
    const harness = await Harness.open(
      storage,
      {
        models: plane.models,
        registry,
        // OptChat replaces transcript compaction: every turn starts from the view.
        settings: { compaction: { enabled: false, backgroundTokens: 0 } },
        onReport: (error) => console.error("pi-durable report", error),
      },
      BACKGROUND_CONTEXT,
    );
    const root = await harness.root(BACKGROUND_CONTEXT, { agent: { model: plane.agentModel } });
    const agent = await root.agent(BACKGROUND_CONTEXT);
    if (agent.model?.provider !== plane.agentModel.provider || agent.model?.modelId !== plane.agentModel.modelId) {
      await root.configure({ model: plane.agentModel }, BACKGROUND_CONTEXT);
    }
    // Continue whatever the previous instance left unfinished (an eviction,
    // a crash or a redeploy mid-turn): Pi Durable resumes from checkpoints.
    return { plane, harness, root, registry };
  }

  private coreExtension() {
    const memory = this.memory;
    const zoom = defineTool({
      name: "zoom",
      description: "Open the line id+n of the view into the two lines of n/2 under it; n = 1 gives the message whole.",
      parameters: Type.Object({ id: Type.Integer({ minimum: 0 }), n: Type.Integer({ minimum: 1 }) }),
      replay: "safe",
      execute: async (args) => textResult(memory.zoom(args.id, args.n)),
    });
    const date = defineTool({
      name: "date",
      description: "The date and time of message id.",
      parameters: Type.Object({ id: Type.Integer({ minimum: 0 }) }),
      replay: "safe",
      execute: async (args) => textResult(memory.date(args.id)),
    });
    const discover = defineTool({
      name: "company_os_discover_tools",
      description: "Discover Company OS catalog tools for the bound company. Use before company_os_describe_tool and company_os_call_tool.",
      parameters: Type.Object({ query: Type.String({ minLength: 1, maxLength: 500 }), limit: Type.Optional(Type.Integer({ minimum: 1, maximum: 50 })) }),
      execute: async (args) =>
        this.companyTool("company_os_discover_tools", args, COMPANY_TOOL_RISK.company_os_discover_tools, (companyId) => ({
          method: "POST",
          path: `/api/company/companies/${companyId}/tools/discover`,
          body: { query: args.query, limit: args.limit },
        })),
    });
    const describe = defineTool({
      name: "company_os_describe_tool",
      description: "Describe one Company OS catalog tool. Call after discover and before call.",
      parameters: Type.Object({ tool_key: Type.String({ minLength: 1, maxLength: 200 }) }),
      execute: async (args) =>
        this.companyTool("company_os_describe_tool", args, COMPANY_TOOL_RISK.company_os_describe_tool, (companyId) => ({
          method: "GET",
          path: `/api/company/companies/${companyId}/tools/${encodeURIComponent(args.tool_key)}/describe`,
        })),
    });
    const call = defineTool({
      name: "company_os_call_tool",
      description:
        "Call a Company OS catalog tool for the bound company. dry_run defaults to true; set it to false only to take the effect. Effects may need a human approval in Company OS.",
      parameters: Type.Object({
        tool_key: Type.String({ minLength: 1, maxLength: 200 }),
        args: Type.Optional(Type.Record(Type.String(), Type.Unknown())),
        discovered_tool_keys: Type.Array(Type.String(), { minItems: 1, maxItems: 50 }),
        described_tool_key: Type.String({ minLength: 1, maxLength: 200 }),
        dry_run: Type.Optional(Type.Boolean()),
      }),
      execute: async (args) =>
        this.companyTool("company_os_call_tool", args, COMPANY_TOOL_RISK.company_os_call_tool, (companyId) => ({
          method: "POST",
          path: `/api/company/companies/${companyId}/tools/${encodeURIComponent(args.tool_key)}/call`,
          body: {
            args: args.args ?? {},
            flow: {
              discovered_tool_keys: args.discovered_tool_keys,
              described_tool_key: args.described_tool_key,
              invoked_by: "companyos-pi-durable",
            },
            dry_run: args.dry_run ?? true,
          },
        })),
    });
    const propose = defineTool({
      name: "self_update_propose",
      description:
        "Propose a new version of your own instructions and/or extension tools. prompt replaces your extra instructions; extension_source is an ES module exporting `tools` (array of {name: 'ext_...', description, parameters: JSON schema of type object}) and `async call(name, input)`; null removes the extension. Nothing changes until a human approves in Company OS and an operator activates it.",
      parameters: Type.Object({
        rationale: Type.String({ minLength: 1, maxLength: 2000 }),
        prompt: Type.Optional(Type.String({ maxLength: 8000 })),
        extension_source: Type.Optional(Type.Union([Type.String(), Type.Null()])),
      }),
      execute: async (args) => {
        try {
          const record = await this.selfUpdates.propose(args);
          return textResult(JSON.stringify(this.publicVersion(record)));
        } catch (error) {
          if (error instanceof SelfUpdateError || error instanceof GovernanceError) return textResult(error.message, true);
          throw error;
        }
      },
    });
    const status = defineTool({
      name: "self_update_status",
      description: "List your self-update versions (without code) and which one is active.",
      parameters: Type.Object({}),
      replay: "safe",
      execute: async () => textResult(JSON.stringify(this.selfUpdates.list())),
    });
    const world = (companyId: string) => `/api/company/companies/${companyId}/world`;
    const worldInspect = defineTool({
      name: "world_inspect",
      description:
        "Inspect the company's living world: its accepted definitions, proposals waiting for a person, and saved state. Set include_guide to true to also get the language guide: read it before you propose a definition.",
      parameters: Type.Object({ include_guide: Type.Optional(Type.Boolean()) }),
      execute: async (args) =>
        this.companyTool("company_os_world_inspect", args, COMPANY_TOOL_RISK.company_os_world_inspect, (companyId) => ({
          world: { method: "GET", path: world(companyId) },
          ...(args.include_guide ? { guide: { method: "GET" as const, path: `${world(companyId)}/guide` } } : {}),
        })),
    });
    const worldHistory = defineTool({
      name: "world_history",
      description:
        "Read one definition's recent versions/events by name, or the exact retained repair reproduction by repair_episode_id. Repair context preserves large args, state, now_ms and pinned dependency sources. Use that context for the regression; recent events and remembered acceptance are not execution authority.",
      parameters: Type.Object({ name: Type.Optional(Type.String({ minLength: 1, maxLength: 200 })), repair_episode_id: Type.Optional(Type.String({ minLength: 1, maxLength: 64 })), limit: Type.Optional(Type.Integer({ minimum: 1, maximum: 200 })) }),
      execute: async (args) => {
        if (!!args.name === !!args.repair_episode_id) return textResult("Give either name or repair_episode_id, exactly one. No request executed.", true);
        return this.companyTool("company_os_world_history", args, COMPANY_TOOL_RISK.company_os_world_history, (companyId): RouteRequest => {
          if (args.repair_episode_id) return { context: { method: "GET", path: `${world(companyId)}/repairs/${encodeURIComponent(args.repair_episode_id)}/context` } };
          const name = encodeURIComponent(args.name!);
          const limit = Math.min(Math.max(Math.trunc(args.limit ?? 20), 1), 200);
          return {
            versions: { method: "GET", path: `${world(companyId)}/definitions?name=${name}&limit=50` },
            events: { method: "GET", path: `${world(companyId)}/events?name=${name}&limit=${limit}` },
          };
        });
      },
    });
    const worldPropose = defineTool({
      name: "world_propose",
      description:
        "Propose one definition: `(defn name \"doc\" [params] body)` in the world's small Lisp, plus worked examples ({args, expect} or {args, expect_error}). Company OS checks it and records it for a person to accept or reject; you cannot accept it. A proposal that fails its checks comes back as a result with check_report (HTTP 422): fix the issues and propose again. To repair an enrolled episode, first call world_history with repair_episode_id. Pass repairs_version_id and include the exact retained args, state and now_ms in a regression example with the correct successful expect. Preserve original examples and check dependent sources. The backend binds a candidate only to its admitted repair task/run; a person must accept the exact candidate before canonical verification. Legacy repair_of_error {event_id, error, args} may describe an occurrence but does not grant repair or completion authority.",
      parameters: Type.Object({
        source: Type.String({ minLength: 1, maxLength: 65_536 }),
        examples: Type.Array(Type.Record(Type.String(), Type.Unknown()), { maxItems: 32 }),
        intent: Type.Optional(Type.String({ maxLength: 2000 })),
        repairs_version_id: Type.Optional(Type.String({ minLength: 1, maxLength: 64 })),
        repair_of_error: Type.Optional(
          Type.Object({ event_id: Type.String({ minLength: 1, maxLength: 64 }), error: Type.Unknown(), args: Type.Optional(Type.Unknown()) }),
        ),
      }),
      execute: async (args) =>
        this.companyTool(
          "company_os_world_propose",
          args,
          COMPANY_TOOL_RISK.company_os_world_propose,
          (companyId) => ({
            method: "POST",
            path: `${world(companyId)}/definitions`,
            body: {
              source: args.source,
              examples: args.examples,
              ...(args.intent ? { intent: args.intent } : {}),
              ...(args.repairs_version_id ? { repairs_version_id: args.repairs_version_id } : {}),
              ...(args.repair_of_error ? { repair_of_error: args.repair_of_error } : {}),
            },
          }),
          [422],
        ),
    });
    const worldCall = defineTool({
      name: "world_call",
      description:
        "Run an accepted definition by name with JSON args (an array), or evaluate a read-only expression over the accepted definitions. No model runs. A failing call is not an error here: it returns outcome.ok false with the error and is recorded in the ledger.",
      parameters: Type.Object({
        name: Type.Optional(Type.String({ minLength: 1, maxLength: 200 })),
        args: Type.Optional(Type.Array(Type.Unknown())),
        expression: Type.Optional(Type.String({ minLength: 1, maxLength: 65_536 })),
        dry_run: Type.Optional(Type.Boolean()),
      }),
      execute: async (args) => {
        const hasName = typeof args.name === "string" && args.name.trim() !== "";
        const hasExpression = typeof args.expression === "string" && args.expression.trim() !== "";
        if (hasName === hasExpression) return textResult("Give either a definition name (with args) or an expression, not both. That call did not execute; earlier completed calls retain their receipts.", true);
        return this.companyTool("company_os_world_call", args, COMPANY_TOOL_RISK.company_os_world_call, (companyId) => ({
          method: "POST",
          path: `${world(companyId)}/calls`,
          body: { ...(hasName ? { name: args.name, args: args.args ?? [] } : { expression: args.expression }),
            ...(args.dry_run !== undefined ? { dry_run: args.dry_run } : {}) },
        }));
      },
    });
    const company: [CompanyToolName, unknown][] = [
      ["company_os_discover_tools", discover],
      ["company_os_describe_tool", describe],
      ["company_os_call_tool", call],
      ["company_os_world_inspect", worldInspect],
      ["company_os_world_history", worldHistory],
      ["company_os_world_propose", worldPropose],
      ["company_os_world_call", worldCall],
    ];
    const offered = company.filter(([name]) => this.offersCompanyTool(name));
    // A bot's approved version could never be activated: activation is an
    // operator route on the legacy name namespace, which cannot address a bot.
    const selfUpdate = !this.meta("bot_identity");
    return defineExtension({
      name: "core",
      sections: [
        section("optchat", () => viewDoc(this.displayName())),
        section("governance", () => governanceDoc({ selfUpdate, world: offered.some(([name]) => name.startsWith("company_os_world_")) })),
      ],
      tools: [zoom, date, ...offered.map(([, tool]) => tool), ...(selfUpdate ? [propose, status] : [])] as ToolRegistration[],
      hooks: [
        hook(GenerationTask, {
          beforeRequest: (request) => ({ messages: this.withView(request.messages) }),
        }),
      ],
    });
  }

  /** The approved extension of the active version, as Pi Durable tools that run in the sandbox. */
  private selfExtension(version: VersionRecord) {
    const tools: ToolRegistration[] = version.manifest.map((tool) =>
      defineTool({
        name: tool.name,
        description: tool.description,
        parameters: Type.Unsafe<Record<string, unknown>>(tool.parameters),
        execute: async (args) => {
          const result = await this.selfUpdates.call(tool.name, args);
          return textResult(result.content, result.isError);
        },
      }) as ToolRegistration,
    );
    return defineExtension({
      name: "self",
      sections: version.prompt ? [section("self_instructions", () => version.prompt)] : [],
      tools,
    });
  }

  /**
   * Whether the model is offered a Company OS tool. With no grant bound every
   * tool is offered and answers that Company OS is not connected. With a grant,
   * a tool is offered only when the host could admit its route call, possibly
   * after a human's one-shot approval; an undecodable grant offers none.
   */
  private offersCompanyTool(name: CompanyToolName): boolean {
    if (!this.companyOs.configured || !this.companyOs.binding()) return true;
    const grant = this.companyOs.grant();
    return grant !== undefined && grantAccess(grant, name, COMPANY_TOOL_RISK[name]) !== "none";
  }

  /** Refresh the core tools so the next turn sees exactly what the current grant admits. */
  private refreshCoreTools(runtime: Runtime): void {
    runtime.registry.install(this.coreExtension());
  }

  private async reloadSelf(): Promise<void> {
    if (!this.runtimePromise) return;
    const { registry } = await this.runtime();
    registry.install(this.selfExtension(this.selfUpdates.active()));
  }

  /** OptChat: the run's first user message carries the view of everything before it. */
  private withView(messages: readonly Message[]): readonly Message[] {
    const view = this.meta("turn_view");
    if (!view) return messages;
    const index = messages.findIndex((message) => message.role === "user");
    if (index < 0) return messages;
    const first = messages[index] as UserMessage;
    const content = typeof first.content === "string" ? [{ type: "text" as const, text: first.content }] : first.content;
    const withView: UserMessage = { ...first, content: [{ type: "text", text: view }, ...content] };
    return [...messages.slice(0, index), withView, ...messages.slice(index + 1)];
  }

  // ---------------------------------------------------------------- Company OS tools

  /**
   * One governed Company OS call: authorize, run the bound route call(s) only
   * on "allow", settle. A request is one route call, or a record of named
   * route calls made under the same authorized action (their bodies are
   * returned under the same names). `resultStatuses` are HTTP statuses that
   * are an answer rather than a failure: the body comes back as
   * `{http_status, ...body}` and the action settles as a success.
   */
  private async companyCall(
    toolName: string,
    input: unknown,
    risk: number,
    request: (companyId: string) => RouteRequest,
    resultStatuses: readonly number[] = [],
    askHuman = true,
  ): Promise<CompanyOutcome> {
    const binding = this.companyOs.binding();
    if (!this.companyOs.configured || !binding) return { status: "unbound" };
    // Refuse locally what the host would refuse at the route even after a
    // person approved it, so no one is asked to approve a call that cannot run.
    const grant = this.companyOs.grant();
    if (!grant) return { status: "refused", reason: "this run's grant could not be read" };
    const access = grantAccess(grant, toolName, risk);
    if (access === "none") {
      return { status: "refused", reason: `this run's grant does not admit ${toolName}${grant.scopes.has(TOOLS_SCOPE) ? "" : ` (it lacks the ${TOOLS_SCOPE} scope)`}` };
    }
    if (access === "approval_only" && !askHuman) return { status: "refused", reason: `${toolName} is outside this run's signed tool ceiling` };
    const asked = request(binding.company_id);
    const calls: Record<string, RouteCall> = isRouteCall(asked) ? { only: asked } : asked;
    const outcome = await this.companyOs.governed(
      {
        kind: "mcp",
        tool_name: toolName,
        targets: [`company:${binding.company_id}`],
        command: await sha256Digest(input),
        risk_score: risk,
      },
      async (authorization) => {
        const bodies: Record<string, unknown> = {};
        for (const [key, { method, path, body }] of Object.entries(calls)) {
          const response = await this.companyOs.boundRequest(authorization, toolName, method, path, body);
          if (resultStatuses.includes(response.status)) {
            bodies[key] = { http_status: response.status, ...(typeof response.body === "object" && response.body !== null ? response.body : { body: response.body }) };
          } else if (toolName === "company_os_world_call" && response.status === 403 &&
            typeof response.body === "object" && response.body !== null &&
            "code" in response.body && "approval_request_id" in response.body &&
            typeof response.body.approval_request_id === "string" && response.body.approval_request_id &&
            (response.body.code === "world_call_approval_required" || response.body.code === "world_call_approval_rejected")) {
            throw new WorldCallApproval(response.body.approval_request_id, response.body.code === "world_call_approval_rejected");
          } else if (response.status >= 400) {
            throw new GovernanceError(`Company OS ${toolName} failed with HTTP ${response.status}: ${JSON.stringify(response.body).slice(0, 2000)}`);
          } else {
            bodies[key] = response.body;
          }
        }
        return isRouteCall(asked) ? bodies.only : bodies;
      },
    );
    if (outcome.status === "done") {
      const receipt = outcome.authorization.receiptEventId ? ` (receipt ${outcome.authorization.receiptEventId})` : "";
      return { status: "done", value: outcome.value, receipt };
    }
    if (outcome.status === "require_approval" && outcome.authorization.decision === "require_approval") {
      return { status: "approval", approvalRequestId: outcome.authorization.approvalRequestId };
    }
    return { status: "refused", reason: outcome.authorization.decision === "deny" ? outcome.authorization.reason : "refused" };
  }

  /** `companyCall`, shaped as a tool result for the model. */
  private async companyTool(
    toolName: string,
    input: unknown,
    risk: number,
    request: (companyId: string) => RouteRequest,
    resultStatuses: readonly number[] = [],
  ) {
    const runId = this.meta("bot_identity") ? this.companyOs.binding()?.run_id : undefined;
    const binding = this.companyOs.binding();
    if (runId && binding) {
      const previous = await this.approvalContinuation.recorded(runId, {
        toolName, input, risk, request: request(binding.company_id), resultStatuses,
      });
      if (previous?.phase === "done" || previous?.phase === "continued") {
        const completed = JSON.parse(previous.result_json ?? "null") as { status?: string; value?: unknown; receipt?: string } | null;
        if (completed?.status !== "done") return textResult("The recorded effect result is unavailable. Review Company OS receipts; this call will not be repeated automatically.", true);
        return textResult(`${JSON.stringify(completed.value)}${completed.receipt ?? ""}`);
      }
      if (previous?.phase === "executing" || previous?.phase === "uncertain") {
        return textResult("Effect outcome is unknown after an interrupted approved call. Review Company OS receipts; this call will not be repeated automatically.", true);
      }
    }
    if (runId && risk > 0 && this.approvalContinuation.ids(runId).length) return textResult("This run is waiting for exact human approval. Its pending writes will resume through Company OS after approval; no additional write was taken.");
    try {
      const outcome = await this.companyCall(toolName, input, risk, request, resultStatuses);
      if (outcome.status === "unbound") {
        return textResult("Company OS is not connected for this agent (no API base or run grant). That call did not execute; earlier completed calls retain their receipts.", true);
      }
      if (outcome.status === "done") return textResult(`${JSON.stringify(outcome.value)}${outcome.receipt}`);
      if (outcome.status === "approval") {
        await this.capturePendingCall(outcome.approvalRequestId, toolName, input, risk, request, resultStatuses);
        return textResult(
          `Company OS requires a human approval before ${toolName} can run (approval_request_id ${outcome.approvalRequestId}). That call did not execute; earlier completed calls retain their receipts. After a person approves it, call the same tool again with the same arguments.`,
        );
      }
      return textResult(`Company OS refused ${toolName}: ${outcome.reason}. That call did not execute; earlier completed calls retain their receipts.`, true);
    } catch (error) {
      if (error instanceof WorldCallApproval) {
        await this.capturePendingCall(error.approvalRequestId, toolName, input, risk, request, resultStatuses, error.rejected);
        return textResult(error.rejected
          ? `Company OS rejected this exact world call (approval_request_id ${error.approvalRequestId}). That pending call was not executed; previously completed calls retain their receipts.`
          : `Company OS requires a human approval before ${toolName} can run (approval_request_id ${error.approvalRequestId}). That call did not execute; earlier completed calls retain their receipts. After a person approves it, call the same tool again with the same arguments.`, error.rejected);
      }
      if (error instanceof GovernanceError) return textResult(error.message, true);
      throw error;
    }
  }

  private async capturePendingCall(approvalId: string, toolName: string, input: unknown, risk: number, request: (companyId: string) => RouteRequest, resultStatuses: readonly number[], rejected = false): Promise<void> {
    if (!this.meta("bot_identity")) return;
    const binding = this.companyOs.binding();
    if (!binding) throw new GovernanceError("pending approval has no bound run");
    await this.approvalContinuation.capture(binding.run_id, approvalId, { toolName, input, risk, request: request(binding.company_id), resultStatuses }, rejected);
  }

  private effectiveBotResult(result: ChatResult): ChatResult {
    const refused = this.approvalContinuation.refusal(result.requestId);
    if (refused) return { status: "unanswered", requestId: result.requestId, reason: refused };
    const ids = this.approvalContinuation.ids(result.requestId);
    if (ids.length) return { status: "waiting_for_approval", requestId: result.requestId, approval_request_ids: ids };
    if (this.approvalContinuation.hasDone(result.requestId)) return { status: "queued", requestId: result.requestId };
    return result;
  }

  /** Unknown effect outcomes are fail-closed, never retried after eviction. */
  private async retryApprovedCalls(runId: string): Promise<void> {
    for (const row of this.approvalContinuation.rows(runId).filter(row => row.phase === "pending")) {
      const context = JSON.parse(row.context_json) as CallContext;
      this.approvalContinuation.phase(row.id, "executing");
      try {
        const outcome = await this.companyCall(context.toolName, context.input, context.risk, () => context.request, context.resultStatuses);
        if (outcome.status === "done") this.approvalContinuation.phase(row.id, "done", outcome);
        else if (outcome.status === "approval") this.approvalContinuation.pendingAgain(row.id, outcome.approvalRequestId);
        else this.approvalContinuation.phase(row.id, "rejected");
      } catch (error) {
        if (error instanceof WorldCallApproval && !error.rejected) this.approvalContinuation.pendingAgain(row.id, error.approvalRequestId);
        else this.approvalContinuation.phase(row.id, error instanceof WorldCallApproval ? "rejected" : "uncertain");
      }
    }
  }

  private enqueueApprovedContinuation(runId: string): boolean {
    const store = this.approvalContinuation;
    if (store.refusal(runId) || store.ids(runId).length || !store.hasDone(runId)) return false;
    const completed = store.rows(runId).filter(row => row.phase === "done");
    // IDs are deterministic and private call arguments never enter this prompt.
    const requestId = `${runId}:approval:${completed[0]!.approval_id}`;
    const text = "The human-approved pending tool calls completed under this same task run. Results: " + JSON.stringify(completed.map(row => JSON.parse(row.result_json ?? "null"))) + " Continue the original task, using these receipts; do not repeat these completed calls.";
    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec("INSERT INTO pi_inbox (request_id,text,created_at) VALUES (?,?,?) ON CONFLICT(request_id) DO NOTHING", requestId, text, new Date().toISOString());
      store.continued(runId);
      this.ctx.storage.sql.exec("UPDATE pi_bot_runs SET terminal=0,submission_id=NULL,result_json=? WHERE run_id=?", JSON.stringify({status:"queued",requestId:runId}),runId);
    });
    return true;
  }

  // ---------------------------------------------------------------- OptChat projection

  /**
   * Project new transcript entries into the OptChat log, in order. Entry ids
   * are stable, so a repeated projection (after a crash) appends nothing twice.
   * Model thoughts are never logged.
   */
  private async syncLog(root: Conversation): Promise<void> {
    const after = Number(this.meta("projected_entry_id") ?? "-1");
    const entries: EntryRecord[] = [];
    let cursor: Parameters<Conversation["entries"]>[2];
    do {
      const page = await root.entries({ minEntryId: (after + 1) as EntryRecord["id"] }, 200, cursor, BACKGROUND_CONTEXT);
      entries.push(...page.items);
      cursor = page.next;
    } while (cursor);
    entries.sort((a, b) => Number(a.id) - Number(b.id));
    for (const entry of entries) {
      if (Number(entry.id) <= after) continue;
      const lines: [Kind, string][] = [];
      const message = entry.model?.[0];
      if (entry.kind === "pi.user" && message?.role === "user") {
        lines.push(["user", textOf(message.content)]);
      } else if (entry.kind === "pi.assistant" && message?.role === "assistant") {
        const assistant = message as AssistantMessage;
        const talk = textOf(assistant.content);
        if (talk.trim()) lines.push(["talk", talk]);
        for (const part of assistant.content) {
          if (part.type === "toolCall") lines.push(["tool", `${part.name} ${JSON.stringify(part.arguments)}`]);
        }
      } else if (entry.kind === "pi.tool-result" && message?.role === "toolResult") {
        lines.push(["echo", `${message.isError ? "error " : ""}${message.toolName}: ${textOf(message.content)}`]);
      }
      lines.forEach(([kind, text], part) => {
        if (text.trim()) this.memory.append(kind, text, `entry:${entry.id}:${part}`);
      });
      this.setMeta("projected_entry_id", String(entry.id));
    }
  }

  /** Run the compactor until the view is settled or the deadline passes. */
  private async compact(plane: ModelPlane, deadline: number): Promise<boolean> {
    const summarize = summarizerFor(plane);
    while (!this.memory.settled() && Date.now() < deadline) {
      const result = await pump(this.memory, summarize, {
        agentName: this.displayName(),
        deadline,
        report: (error) => console.error("optchat compactor", error),
      });
      if (result.built === 0) break;
    }
    // Merges that are not needed for the view yet are built too, as time allows.
    if (this.memory.settled() && Date.now() < deadline) {
      await pump(this.memory, summarize, { agentName: this.displayName(), deadline });
    }
    if (this.memory.failures().length > 0) await this.armAlarm(this.memory.config.retryMs);
    return this.memory.settled();
  }

  private async armAlarm(delayMs: number): Promise<void> {
    const at = Date.now() + delayMs;
    const current = await this.ctx.storage.getAlarm();
    if (current === null || current > at) await this.ctx.storage.setAlarm(at);
  }

  // ---------------------------------------------------------------- world steward

  private worldStewardEnabled(): boolean {
    return this.meta("world_steward") === "1";
  }

  private worldSweepMs(): number {
    const parsed = Number(this.env.WORLD_STEWARD_INTERVAL_MS);
    return Number.isFinite(parsed) && parsed >= 1_000 ? parsed : WORLD_SWEEP_MS;
  }

  /** Arm the alarm for the next sweep, when the steward is on and has a grant to read with. */
  private async armWorldSweep(): Promise<void> {
    if (!this.worldStewardEnabled() || !this.companyOs.configured || !this.companyOs.binding()) return;
    await this.armAlarm(Math.max(0, Number(this.meta("world_steward_next_at") ?? "0") - Date.now()));
  }

  /** Read and remember world events. Repair dispatch belongs to admitted /wake runs. */
  sweepWorld(): Promise<WorldSweep> {
    const sweep = this.worldSweepTail.then(() => this.sweepWorldInner());
    this.worldSweepTail = sweep.catch(() => undefined);
    return sweep;
  }

  private async sweepWorldInner(): Promise<WorldSweep> {
    if (!this.worldStewardEnabled()) return { status: "disabled", ...NO_SWEEP };
    if (!this.companyOs.configured || !this.companyOs.binding()) return { status: "unbound", ...NO_SWEEP };
    this.setMeta("world_steward_next_at", String(Date.now() + this.worldSweepMs()));
    let sweep: WorldSweep = { status: "done", ...NO_SWEEP };
    try {
      for (let page = 0; page < 20; page++) {
        const after = Number(this.meta("world_projection_cursor") ?? "0");
        // The observer never asks a person to approve a read (askHuman false).
        const outcome = await this.companyCall("company_os_world_history", { steward: "projection", after, limit: WORLD_EVENTS_LIMIT }, COMPANY_TOOL_RISK.company_os_world_history, (companyId) => ({
          method: "GET",
          path: `/api/company/companies/${companyId}/world/projection?after=${after}&limit=${WORLD_EVENTS_LIMIT}`,
        }), [], false);
        if (outcome.status === "approval") { sweep = { ...sweep, status: "approval_required", reason: `approval_request_id ${outcome.approvalRequestId}` }; break; }
        if (outcome.status === "refused" || outcome.status === "unbound") { sweep = { ...sweep, status: "refused", reason: outcome.status === "refused" ? outcome.reason : "unbound" }; break; }
        const body = outcome.value as { entries?: Array<WorldEvent & { sequence: number }>; cursor?: number; has_more?: boolean; gap?: boolean } | null;
        if (!body || body.gap !== false || !Array.isArray(body.entries) || !Number.isSafeInteger(body.cursor) || body.cursor! < after || typeof body.has_more !== "boolean") throw new GovernanceError("World projection unavailable, malformed, or retention gap; cursor retained");
        let sequence = after;
        for (const event of body.entries) {
          if (!event || typeof event.id !== "string" || !event.id || typeof event.kind !== "string" || !Number.isSafeInteger(event.sequence) || event.sequence <= sequence || event.sequence > body.cursor!) throw new GovernanceError("World projection is not strictly ordered; cursor retained");
          sequence = event.sequence;
        }
        if (body.has_more && (body.entries.length === 0 || body.cursor === after)) throw new GovernanceError("World projection did not advance; cursor retained");
        const pageResult = this.ctx.storage.transactionSync(() => {
          const result = this.absorbWorldEvents(body.entries!);
          this.setMeta("world_projection_cursor", String(body.cursor));
          return result;
        });
        sweep = { ...sweep, fetched: sweep.fetched + pageResult.fetched, projected: sweep.projected + pageResult.projected };
        if (!body.has_more) break;
        if (page === 19) this.setMeta("world_steward_next_at", "0");
      }
    } catch (error) {
      console.error("pi world observer sweep", error);
      sweep = { ...sweep, status: "error", reason: error instanceof Error ? error.message : String(error) };
    }
    this.setMeta("world_steward_last_sweep", JSON.stringify({ ...sweep, at: new Date().toISOString() }));
    return sweep;
  }

  /** Observation never grants work authority, including failures caused by this bot. */
  private absorbWorldEvents(events: readonly WorldEvent[]): WorldSweep {
    const valid = events.filter((event) => event && typeof event.id === "string" && event.id && typeof event.kind === "string");
    const projected = this.memory.projectWorldEvents(valid).appended;
    return { status: "done", fetched: valid.length, projected, enqueued: 0, deferred: 0, ownSkipped: 0 };
  }

  private worldStewardStatus() {
    const parse = (key: string) => {
      const raw = this.meta(key);
      return raw ? (JSON.parse(raw) as unknown) : null;
    };
    return {
      enabled: this.worldStewardEnabled(),
      mode: "observer",
      legacyPending: Number(this.ctx.storage.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM pi_inbox WHERE request_id LIKE 'world-repair:%'").one().n),
      cutover: this.ctx.storage.sql.exec("SELECT 1 FROM pi_inbox WHERE request_id LIKE 'world-repair:%' LIMIT 1").toArray().length ? "review_required" : "complete",
      since: this.meta("world_steward_since") ?? null,
      cursor: Number(this.meta("world_projection_cursor") ?? "0"),
      legacyCursor: parse("world_cursor"),
      lastSweep: parse("world_steward_last_sweep"),
      repairsQueued: Number(this.ctx.storage.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM pi_world_failures").one().n),
    };
  }

  private async setWorldStewardInner(agent: string, enabled: unknown) {
    this.identify(agent);
    if (typeof enabled !== "boolean") throw new RequestError("enabled must be true or false");
    if (enabled && !this.worldStewardEnabled()) {
      // Failures recorded before this moment are history, not new work.
      this.setMeta("world_steward_since", new Date().toISOString());
      this.setMeta("world_steward_next_at", "0");
    }
    this.setMeta("world_steward", enabled ? "1" : "0");
    if (enabled) await this.armAlarm(this.worldSweepMs());
    return this.worldStewardStatus();
  }

  // ---------------------------------------------------------------- turns

  private async busy(runtime: Runtime): Promise<boolean> {
    if (this.turnActive) return true;
    const inspection = await runtime.harness.inspect(BACKGROUND_CONTEXT);
    return inspection.tasks.length > 0 || inspection.submissions.length > 0;
  }

  private serial<T>(fn: () => Promise<T>): Promise<T> {
    const next = this.turnTail.then(fn, fn);
    this.turnTail = next.catch(() => undefined);
    return next;
  }

  private async chatInner(agent: string, input: { text: string; requestId?: string }): Promise<ChatResult> {
    if (this.meta("bot_identity")) throw new RequestError("bot runs require the wake endpoint", 403);
    this.identify(agent);
    if (typeof input?.text !== "string" || !input.text.trim() || input.text.length > MAX_INPUT_CHARS) {
      throw new RequestError(`text must be a non-empty string of at most ${MAX_INPUT_CHARS} characters`);
    }
    const requestId = input.requestId ?? crypto.randomUUID();
    if (!/^[A-Za-z0-9._:-]{1,128}$/.test(requestId)) throw new RequestError("invalid requestId");
    const runtime = await this.runtime();
    if (await this.busy(runtime)) {
      // OptChat: messages sent while the agent works reach it between tool calls.
      await runtime.root.submit({ type: "input", content: input.text, whenBusy: "steer", requestId }, BACKGROUND_CONTEXT);
      await this.armAlarm(1_000);
      return { status: "steered", requestId };
    }
    this.ctx.storage.sql.exec(
      "INSERT INTO pi_inbox (request_id, text, created_at) VALUES (?, ?, ?) ON CONFLICT(request_id) DO NOTHING",
      requestId,
      input.text,
      new Date().toISOString(),
    );
    return this.serial(() => this.drain(runtime, requestId, Date.now() + TURN_WAIT_MS));
  }

  /** Start one turn with everything queued, once the memory view is fully summarized. */
  private async drain(runtime: Runtime, requestId: string | undefined, deadline: number): Promise<ChatResult> {
    const queued = this.ctx.storage.sql
      .exec<{ seq: number; request_id: string; text: string }>("SELECT seq, request_id, text FROM pi_inbox WHERE request_id NOT LIKE 'world-repair:%' ORDER BY seq")
      .toArray();
    if (queued.length === 0) {
      return requestId ? { status: "queued", requestId } : { status: "queued", requestId: "" };
    }
    const last = queued[queued.length - 1]!;
    const resultId = requestId ?? (this.meta("bot_identity") ? this.companyOs.binding()?.run_id : undefined) ?? last.request_id;
    if (await this.busy(runtime)) {
      await this.armAlarm(1_000);
      return { status: "queued", requestId: resultId };
    }
    await this.syncLog(runtime.root);
    // OptChat §6: never start a turn on an unsummarized view; wait instead.
    if (!(await this.compact(runtime.plane, Math.min(deadline, Date.now() + COMPACT_WAIT_MS)))) {
      await this.armAlarm(this.memory.config.retryMs);
      return { status: "waiting_for_memory", requestId: resultId };
    }
    this.turnActive = true;
    let submission;
    try {
      // The view is rendered before the new messages enter the log.
      this.setMeta("turn_view", this.memory.render());
      // Each turn starts fresh: a reset heads the context, then the input,
      // with exactly the tools the currently bound grant admits.
      this.refreshCoreTools(runtime);
      await runtime.root.reset(undefined, BACKGROUND_CONTEXT);
      submission = await runtime.root.submit(
        { type: "input", content: queued.map((row) => row.text).join("\n\n"), requestId: `turn:${last.request_id}` },
        BACKGROUND_CONTEXT,
      );
      if (this.meta("bot_identity")) this.ctx.storage.sql.exec("UPDATE pi_bot_runs SET submission_id = ? WHERE run_id = ?", submission.id, this.companyOs.binding()?.run_id ?? last.request_id);
      // Preserve legacy repair turns for reviewed correlation/disposition.
      this.ctx.storage.transactionSync(() => {
        for (const row of queued) this.ctx.storage.sql.exec("DELETE FROM pi_inbox WHERE seq = ?", row.seq);
      });
    } finally {
      this.turnActive = false;
    }
    await this.armAlarm(5_000); // resumes the turn if this instance goes away
    let settled;
    try {
      settled = await withDeadline(deadline - Date.now(), (context) => submission.wait(context));
    } catch {
      return { status: "running", requestId: resultId };
    }
    await this.syncLog(runtime.root);
    await this.armAlarm(0); // summarize the new messages in the background
    if (settled.status === "done" && settled.type === "input") {
      return { status: "answered", requestId: resultId, answer: await this.replyText(runtime.root, settled.answer) };
    }
    return { status: "unanswered", requestId: resultId, reason: settled.status === "unanswered" ? settled.reason : settled.status };
  }

  /** Text of the assistant entry that answered a submission. */
  private async replyText(root: Conversation, answer: EntryRecord["id"]): Promise<string> {
    const entry = await root.commit((tx) => tx.entry(AssistantEntry, answer), BACKGROUND_CONTEXT);
    const message = entry?.model?.[0];
    return message?.role === "assistant" ? textOf((message as AssistantMessage).content) : "";
  }

  /** Background work: resume interrupted runs, summarize, start queued turns. */
  override async alarm(): Promise<void> {
    if (!this.meta("agent_name")) return;
    const deadline = Date.now() + ALARM_WORK_MS;
    try {
      const pinned = this.meta("bot_identity");
      if (pinned) {
        const binding = this.companyOs.binding();
        const row = binding && this.ctx.storage.sql.exec<{ task_id: string }>("SELECT task_id FROM pi_bot_runs WHERE run_id = ?", binding.run_id).toArray()[0];
        if (!binding || !row) throw new GovernanceError("bot run binding is missing");
        await verifyWake(this.env, { ...JSON.parse(pinned) as BotIdentity, run_id: binding.run_id, task_id: row.task_id, prompt: "resume", run_binding: binding });
      }
      const botRunId = pinned ? this.companyOs.binding()?.run_id : undefined;
      if (botRunId && (this.approvalContinuation.ids(botRunId).length || this.approvalContinuation.refusal(botRunId))) {
        await this.refreshBotResult(botRunId);
        return;
      }
      if (botRunId) this.enqueueApprovedContinuation(botRunId);
      const runtime = await this.runtime();
      if (this.turnActive) {
        await this.armAlarm(1_000);
        return;
      }
      await withDeadline(deadline - Date.now() - COMPACT_WAIT_MS, (context) => runtime.harness.waitForIdle(context)).catch(() => undefined);
      await this.syncLog(runtime.root);
      // The world observer projects events without scheduling repair turns; a
      // failure there must not hold up compaction or the queued turns.
      if (this.worldStewardEnabled() && Date.now() >= Number(this.meta("world_steward_next_at") ?? "0")) {
        await this.sweepWorld().catch((error: unknown) => console.error("pi world steward", error));
      }
      await this.serial(async () => {
        await this.compact(runtime.plane, Math.min(deadline, Date.now() + COMPACT_WAIT_MS));
        await this.refreshBotRun(runtime);
        const result = await this.drain(runtime, undefined, deadline);
        if (result.requestId) this.saveBotResult(result);
        await this.refreshBotRun(runtime);
      });
      if (await this.busy(runtime)) await this.armAlarm(5_000);
      await this.armWorldSweep();
    } catch (error) {
      // Handle failures here instead of relying on the platform's alarm retries.
      console.error("pi agent alarm", error);
      await this.armAlarm(this.memory.config.retryMs);
    }
  }

  // ---------------------------------------------------------------- operator surface

  private async statusInner(agent: string) {
    this.identify(agent);
    return {
      agent,
      memory: this.memory.stats(),
      compactorFailures: this.memory.failures(),
      inbox: Number(this.ctx.storage.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM pi_inbox").one().n),
      companyOs: this.companyOs.describe(),
      activeVersion: this.selfUpdates.active().version,
      worldSteward: this.worldStewardStatus(),
      alarm: await this.ctx.storage.getAlarm(),
    };
  }

  private async viewInner(agent: string): Promise<{ view: string }> {
    this.identify(agent);
    return { view: this.memory.render() };
  }

  private async zoomInner(agent: string, id: number, n: number): Promise<{ text: string }> {
    this.identify(agent);
    return { text: this.memory.zoom(id, n) };
  }

  private async logInner(agent: string, from: number, limit: number) {
    this.identify(agent);
    const messages: LogMessage[] = [];
    const total = this.memory.count();
    for (let i = Math.max(0, from); i < Math.min(total, from + Math.min(Math.max(1, limit), 500)); i++) {
      const message = this.memory.message(i);
      if (message) messages.push(message);
    }
    return { total, messages };
  }

  private async bindRunInner(agent: string, binding: unknown) {
    this.identify(agent);
    if (this.meta("bot_identity")) throw new RequestError("bot grants require the wake endpoint", 403);
    this.companyOs.bind(binding);
    await this.armWorldSweep();
    return this.companyOs.describe();
  }

  private publicVersion(record: VersionRecord) {
    const { extensionSource: _source, ...rest } = record;
    return rest;
  }

  private async listSelfUpdatesInner(agent: string) {
    this.identify(agent);
    return { active: this.selfUpdates.active().version, versions: this.selfUpdates.list(), events: this.selfUpdates.events() };
  }

  private async getSelfUpdateInner(agent: string, version: number) {
    this.identify(agent);
    const record = this.selfUpdates.get(version);
    if (!record) throw new SelfUpdateError(`no version ${version}`, 404);
    return record;
  }

  /** Operator: activate a proposal once its Company OS approval exists. */
  private async activateSelfUpdateInner(agent: string, version: number) {
    this.identify(agent);
    const record = await this.selfUpdates.requestApproval(version);
    if (record.status === "active") {
      await this.reloadSelf();
      this.memory.append("note", `self-update: version ${version} activated after Company OS approval ${record.approvalRequestId}`, `self-update:${version}:activated`);
    }
    return this.publicVersion(record);
  }

  /** Operator: restore a previously approved version (or the baseline, 0). */
  private async rollbackSelfUpdateInner(agent: string, version: number, reason: string) {
    this.identify(agent);
    if (typeof reason !== "string" || !reason.trim()) throw new SelfUpdateError("a rollback reason is required");
    const record = this.selfUpdates.rollback(version, reason);
    await this.reloadSelf();
    const seq = this.selfUpdates.events().length;
    this.memory.append("note", `self-update: rolled back to version ${version}: ${reason}`, `self-update:rollback:${seq}`);
    return this.publicVersion(record);
  }

  private pinBot(identity: BotIdentity): void {
    const current = this.meta("bot_identity");
    if (current && botKey(JSON.parse(current) as BotIdentity) !== botKey(identity)) throw new RequestError("bot identity does not match this Durable Object", 409);
  }

  private saveBotResult(result: ChatResult): void {
    result = this.effectiveBotResult(result);
    this.ctx.storage.sql.exec("UPDATE pi_bot_runs SET result_json = ?, terminal = ? WHERE run_id = ?", JSON.stringify(result), result.status === "answered" || result.status === "unanswered" ? 1 : 0, result.requestId);
  }

  private async refreshBotRun(runtime: Runtime): Promise<void> {
    const row = this.ctx.storage.sql.exec<{ run_id: string; submission_id: string | null }>("SELECT run_id, submission_id FROM pi_bot_runs WHERE terminal = 0 LIMIT 1").toArray()[0];
    if (!row?.submission_id) return;
    const submission = await runtime.harness.submission(row.submission_id as unknown as SubmissionId, BACKGROUND_CONTEXT);
    const settled = await submission?.status(BACKGROUND_CONTEXT);
    if (settled?.type === "input" && settled.status === "done") this.saveBotResult({ status: "answered", requestId: row.run_id, answer: await this.replyText(runtime.root, settled.answer) });
    else if (settled?.status === "unanswered") this.saveBotResult({ status: "unanswered", requestId: row.run_id, reason: settled.reason });
  }

  private async wakeInner(wake: BotWake): Promise<ChatResult> {
    this.pinBot(wake);
    // Online checks run for retries too, so a revoked token cannot read a cached answer.
    await verifyWake(this.env, wake);
    const digest = await sha256Digest({ task_id: wake.task_id, prompt: wake.prompt });
    const existing = this.ctx.storage.sql.exec<{ task_id: string; prompt_digest: string; result_json: string; terminal: number }>("SELECT task_id, prompt_digest, result_json, terminal FROM pi_bot_runs WHERE run_id = ?", wake.run_id).toArray()[0];
    if (existing) {
      if (existing.task_id !== wake.task_id || existing.prompt_digest !== digest) throw new RequestError("run wake differs from its admitted input", 409);
      this.ctx.storage.transactionSync(() => {
        this.ctx.storage.sql.exec("UPDATE pi_bot_runs SET binding_json = ? WHERE run_id = ?", JSON.stringify(wake.run_binding), wake.run_id);
        // A completed older run can be retried while a newer run owns tools.
        // Renew its private binding without changing that newer global grant.
        if (this.companyOs.binding()?.run_id === wake.run_id) this.companyOs.bind(wake.run_binding);
      });
      // Replaying completed A must not open a scheduler that could resume B.
      // Pending same-run recovery runs through the alarm's own authority check.
      await this.refreshBotResult(wake.run_id);
      if (wake.approval_continuation && this.approvalContinuation.ids(wake.run_id).length && this.companyOs.binding()?.run_id === wake.run_id) {
        const runtime = await this.runtime(false);
        // Withdraw and join the old waiting generation before any exact retry.
        // It cannot race to consume an approval outside this durable controller.
        if (await this.busy(runtime)) await runtime.root.abort(BACKGROUND_CONTEXT);
        if (!(await this.busy(runtime))) {
          await this.retryApprovedCalls(wake.run_id);
          if (this.enqueueApprovedContinuation(wake.run_id)) {
            const result = await this.drain(runtime, wake.run_id, Date.now() + 1_000);
            this.saveBotResult(result);
          } else this.saveBotResult({ status: "queued", requestId: wake.run_id });
        }
      }
      if (!existing.terminal && this.companyOs.binding()?.run_id === wake.run_id) await this.armAlarm(0);
      return JSON.parse(this.ctx.storage.sql.exec<{ result_json: string }>("SELECT result_json FROM pi_bot_runs WHERE run_id = ?", wake.run_id).one().result_json) as ChatResult;
    }
    if (this.ctx.storage.sql.exec("SELECT run_id FROM pi_bot_runs WHERE terminal = 0 LIMIT 1").toArray().length) throw new RequestError("another bot run is active", 409);
    // Bind identity, grant and inbox together before the model can run. Serial
    // ownership includes verification and drain; another wake cannot replace it.
    this.ctx.storage.transactionSync(() => {
      this.setMeta("bot_identity", JSON.stringify(botIdentity(wake.company_id, wake.company_agent_id)));
      this.identify(`bot-${wake.company_agent_id}`);
      this.companyOs.bind(wake.run_binding);
      this.ctx.storage.sql.exec("INSERT INTO pi_bot_runs (run_id, task_id, prompt_digest, result_json, binding_json) VALUES (?, ?, ?, ?, ?)", wake.run_id, wake.task_id, digest, JSON.stringify({ status: "queued", requestId: wake.run_id }), JSON.stringify(wake.run_binding));
      this.ctx.storage.sql.exec("INSERT INTO pi_inbox (request_id, text, created_at) VALUES (?, ?, ?)", wake.run_id, wake.prompt, new Date().toISOString());
    });
    await this.armAlarm(0);
    const runtime = await this.runtime();
    const result = await this.drain(runtime, wake.run_id, Date.now() + 1_000);
    this.saveBotResult(result);
    return this.effectiveBotResult(result);
  }

  wake(wake: BotWake) {
    // Re-validate the RPC shape; the DO remains an independent trust boundary.
    return guarded(() => this.serial(() => this.wakeInner(parseWake({ ...wake, schema: "hsm.company_os.external_adapter.wake.v1", instructions_bundle: { run_binding: wake.run_binding } }))));
  }

  /** Result polling reads checkpoints without opening a scheduler or model. */
  private async refreshBotResult(runId: string): Promise<void> {
    const row = this.ctx.storage.sql.exec<{ submission_id: string | null; terminal: number }>("SELECT submission_id, terminal FROM pi_bot_runs WHERE run_id = ?", runId).toArray()[0];
    if (!row?.submission_id || row.terminal) return;
    const storage = await SqliteStorage.open(new DurableObjectSqliteDatabase(this.ctx.storage));
    try {
      const settled = await storage.submission(row.submission_id as unknown as SubmissionId, BACKGROUND_CONTEXT);
      if (settled?.type === "input" && settled.status === "done") {
        const entry = await storage.entry(settled.answer, BACKGROUND_CONTEXT);
        const message = entry?.entry.model?.[0];
        this.saveBotResult({ status: "answered", requestId: runId, answer: message?.role === "assistant" ? textOf((message as AssistantMessage).content) : "" });
      } else if (settled?.status === "unanswered") this.saveBotResult({ status: "unanswered", requestId: runId, reason: settled.reason });
    } finally { await storage.close(BACKGROUND_CONTEXT); }
  }

  runStatus(identity: BotIdentity, runId: string) {
    return guarded(() => this.serial(async () => {
      identity = botIdentity(identity.company_id, identity.company_agent_id);
      this.pinBot(identity);
      const row = this.ctx.storage.sql.exec<{ task_id: string; result_json: string; binding_json: string | null }>("SELECT task_id, result_json, binding_json FROM pi_bot_runs WHERE run_id = ?", runId).toArray()[0];
      const binding = row?.binding_json ? validateRunBinding(JSON.parse(row.binding_json)) : undefined;
      if (!row || !binding || binding.run_id !== runId) throw new RequestError("run not found", 404);
      await verifyWake(this.env, { ...identity, run_id: runId, task_id: row.task_id, prompt: "status", run_binding: binding }, { purpose: "result" });
      await this.refreshBotResult(runId);
      return JSON.parse(this.ctx.storage.sql.exec<{ result_json: string }>("SELECT result_json FROM pi_bot_runs WHERE run_id = ?", runId).one().result_json) as ChatResult;
    }));
  }

  // ---------------------------------------------------------------- RPC entry points

  chat(agent: string, input: { text: string; requestId?: string }) {
    return guarded(() => this.chatInner(agent, input));
  }
  status(agent: string) {
    return guarded(() => this.statusInner(agent));
  }
  view(agent: string) {
    return guarded(() => this.viewInner(agent));
  }
  zoom(agent: string, id: number, n: number) {
    return guarded(() => this.zoomInner(agent, id, n));
  }
  log(agent: string, from: number, limit: number) {
    return guarded(() => this.logInner(agent, from, limit));
  }
  bindRun(agent: string, binding: unknown) {
    return guarded(() => this.bindRunInner(agent, binding));
  }
  setWorldSteward(agent: string, enabled: unknown) {
    return guarded(() => this.setWorldStewardInner(agent, enabled));
  }
  listSelfUpdates(agent: string) {
    return guarded(() => this.listSelfUpdatesInner(agent));
  }
  getSelfUpdate(agent: string, version: number) {
    return guarded(() => this.getSelfUpdateInner(agent, version));
  }
  activateSelfUpdate(agent: string, version: number) {
    return guarded(() => this.activateSelfUpdateInner(agent, version));
  }
  rollbackSelfUpdate(agent: string, version: number, reason: string) {
    return guarded(() => this.rollbackSelfUpdateInner(agent, version, reason));
  }
}
