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
  GenerationTask,
  Harness,
  hook,
  type Registry,
  section,
  type ToolRegistration,
} from "@earendil-works/pi-durable";
import { SqliteStorage } from "@earendil-works/pi-durable/storage/sqlite";
import { CompanyOsPlane, GovernanceError, sha256Digest } from "./company-os.ts";
import { DurableObjectSqliteDatabase } from "./do-sqlite.ts";
import { createModelPlane, type ModelPlane, summarizerFor } from "./models.ts";
import { pump } from "./optchat/compactor.ts";
import { DEFAULT_MEMORY_CONFIG, type Kind, type MemoryConfig, type Message as LogMessage, OptChatMemory } from "./optchat/memory.ts";
import { SelfUpdateError, SelfUpdates, type VersionRecord } from "./self-update.ts";

export const AGENT_NAME = /^[a-z0-9][a-z0-9._-]{0,62}$/;
const MAX_INPUT_CHARS = 100_000;
const TURN_WAIT_MS = 120_000;
const COMPACT_WAIT_MS = 60_000;
const ALARM_WORK_MS = 600_000;

export function viewDoc(name: string): string {
  return [
    `The view: the whole chat between ${name} and the people it works for, oldest first, inside <chat> tags, as one-line summaries. Each line is`,
    "",
    "  id+n|text   the n messages from id on, summarized (newlines shown as spaces)",
    "",
    "A summary tags each item with its kind: user (the people's words), talk (your replies), tool (your tool calls), echo (their results), note (memories from elsewhere) or work (a background report). A short message is its own line, word for word. Recent lines cover one message each; the older the messages, the more a line covers. No message appears in full, not even the last ones.",
    "",
    "Navigating: zoom(id, n) opens line id+n into the two lines of n/2 messages it was made from; zoom(id, 1) gives message id in full. Zoom whenever a summary only mentions something you need, such as what your last reply said, a decision, a past attempt or where something is, before you act, guess or ask. date(id) gives the date and time of message id.",
    "",
    "You keep no memory between turns: each turn starts with the view and the new message. Summaries keep little of tool output, so say in your reply what you learned that will matter later.",
  ].join("\n");
}

const GOVERNANCE_DOC = [
  "Company OS is your tool and governance plane. Company OS tools act for a company under a signed run grant; every call is authorized and receipted by Company OS. When a call needs a human approval, nothing has happened yet: tell the person what is waiting, and call the same tool again with the same arguments after they approve. Never claim an effect that a tool result does not show.",
  "",
  "You may propose changes to your own instructions and extension tools with self_update_propose. A proposal does nothing until a human approves it in Company OS and an operator activates it; extension code runs in a sandbox with no network and no secrets.",
].join("\n");

export type ChatResult =
  | { readonly status: "answered"; readonly requestId: string; readonly answer: string }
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
`;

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

function textResult(text: string, isError = false) {
  return { content: [{ type: "text" as const, text }], isError };
}

export class PiAgent extends DurableObject<Env> {
  readonly memory: OptChatMemory;
  readonly companyOs: CompanyOsPlane;
  readonly selfUpdates: SelfUpdates;
  private runtimePromise: Promise<Runtime> | undefined;
  private turnTail: Promise<unknown> = Promise.resolve();
  private turnActive = false;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const sql = ctx.storage.sql;
    sql.exec(META_SCHEMA);
    this.memory = new OptChatMemory(sql, PiAgent.memoryConfig(env));
    this.companyOs = new CompanyOsPlane(sql, { apiBase: env.COMPANY_OS_API_BASE ?? "", bearerToken: env.COMPANY_OS_BEARER_TOKEN });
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
  runtime(): Promise<Runtime> {
    this.runtimePromise ??= this.openRuntime().catch((error: unknown) => {
      this.runtimePromise = undefined;
      throw error;
    });
    return this.runtimePromise;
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
    harness.resume();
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
        this.companyTool("company_os_discover_tools", args, 0, (companyId) => ({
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
        this.companyTool("company_os_describe_tool", args, 0, (companyId) => ({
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
        this.companyTool("company_os_call_tool", args, 0.7, (companyId) => ({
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
    return defineExtension({
      name: "core",
      sections: [
        section("optchat", () => viewDoc(this.displayName())),
        section("governance", () => GOVERNANCE_DOC),
      ],
      tools: [zoom, date, discover, describe, call, propose, status],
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

  private async companyTool(
    toolName: string,
    input: unknown,
    risk: number,
    request: (companyId: string) => { method: "GET" | "POST"; path: string; body?: unknown },
  ) {
    try {
      const binding = this.companyOs.binding();
      if (!this.companyOs.configured || !binding) {
        return textResult("Company OS is not connected for this agent (no API base or run grant). Nothing was done.", true);
      }
      const { method, path, body } = request(binding.company_id);
      const outcome = await this.companyOs.governed(
        {
          kind: "mcp",
          tool_name: toolName,
          targets: [`company:${binding.company_id}`],
          command: await sha256Digest(input),
          risk_score: risk,
        },
        async (authorization) => {
          const response = await this.companyOs.boundRequest(authorization, toolName, method, path, body);
          if (response.status >= 400) throw new GovernanceError(`Company OS ${toolName} failed with HTTP ${response.status}: ${JSON.stringify(response.body).slice(0, 2000)}`);
          return response.body;
        },
      );
      if (outcome.status === "done") {
        const receipt = outcome.authorization.receiptEventId ? ` (receipt ${outcome.authorization.receiptEventId})` : "";
        return textResult(`${JSON.stringify(outcome.value)}${receipt}`);
      }
      if (outcome.status === "require_approval" && outcome.authorization.decision === "require_approval") {
        return textResult(
          `Company OS requires a human approval before ${toolName} can run (approval_request_id ${outcome.authorization.approvalRequestId}). Nothing was done. After a person approves it, call the same tool again with the same arguments.`,
        );
      }
      const reason = outcome.authorization.decision === "deny" ? outcome.authorization.reason : "refused";
      return textResult(`Company OS refused ${toolName}: ${reason}. Nothing was done.`, true);
    } catch (error) {
      if (error instanceof GovernanceError) return textResult(error.message, true);
      throw error;
    }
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
      .exec<{ seq: number; request_id: string; text: string }>("SELECT seq, request_id, text FROM pi_inbox ORDER BY seq")
      .toArray();
    if (queued.length === 0) {
      return requestId ? { status: "queued", requestId } : { status: "queued", requestId: "" };
    }
    const last = queued[queued.length - 1]!;
    const resultId = requestId ?? last.request_id;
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
      // Each turn starts fresh: a reset heads the context, then the input.
      await runtime.root.reset(undefined, BACKGROUND_CONTEXT);
      submission = await runtime.root.submit(
        { type: "input", content: queued.map((row) => row.text).join("\n\n"), requestId: `turn:${last.request_id}` },
        BACKGROUND_CONTEXT,
      );
      this.ctx.storage.sql.exec("DELETE FROM pi_inbox WHERE seq <= ?", last.seq);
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
      const runtime = await this.runtime();
      if (this.turnActive) {
        await this.armAlarm(1_000);
        return;
      }
      await withDeadline(deadline - Date.now() - COMPACT_WAIT_MS, (context) => runtime.harness.waitForIdle(context)).catch(() => undefined);
      await this.syncLog(runtime.root);
      await this.serial(async () => {
        await this.compact(runtime.plane, Math.min(deadline, Date.now() + COMPACT_WAIT_MS));
        await this.drain(runtime, undefined, deadline);
      });
      if (await this.busy(runtime)) await this.armAlarm(5_000);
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
    this.companyOs.bind(binding);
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
