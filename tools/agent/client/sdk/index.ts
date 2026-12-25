// The names of omp's SDK (createAgentSession, SessionManager, Settings,
// ModelRegistry, ...) over our program: a session is `agent chat --rpc` as a
// child, and its events are the frames of omp's RPC protocol, which are the
// SDK's events. No dependencies; Node 23.6 or newer, or Bun, runs it as it is.
//
// What differs from the package in one process: each session is a program of its
// own, so objects are not shared with it. Tools of your own are lent to it
// (`customTools`); extensions are named by their files. Nothing is approved
// that the program would have asked about, unless the settings allow it.
import { type ChildProcess, spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";

export type AgentSessionEvent = { type: string; [more: string]: any };
export type Model = { provider: string; id: string; [more: string]: unknown };
export type CustomTool = {
  name: string;
  label?: string;
  description: string;
  /** A JSON schema of what it takes. */
  parameters?: object;
  execute: (toolCallId: string, params: any) => unknown;
};

/** The program run: `AGENT_PROGRAM`, else `agent` from PATH. */
const program = () => process.env.AGENT_PROGRAM ?? "agent";

class Rpc {
  child: ChildProcess;
  listeners = new Set<(frame: AgentSessionEvent) => void>();
  #waiting = new Map<string, { yes: (x: any) => void; no: (e: Error) => void }>();
  #results = new Map<string, (x: any) => void>();
  #count = 0;
  #errors = "";
  ended: Error | null = null;
  gone: Promise<void>;
  ready: Promise<void>;

  constructor(words: string[], cwd: string) {
    this.child = spawn(program(), words, { cwd, stdio: ["pipe", "pipe", "pipe"] });
    this.child.stderr!.setEncoding("utf8").on("data", (x: string) => {
      this.#errors = (this.#errors + x).slice(-4000);
    });
    this.child.stdin!.on("error", () => {});
    let yes!: () => void;
    let no!: (e: Error) => void;
    this.ready = new Promise((a, b) => {
      yes = a;
      no = b;
    });
    createInterface({ input: this.child.stdout! }).on("line", (line) => {
      const frame = JSON.parse(line);
      if (frame.type === "ready") yes();
      else this.#hear(frame);
    });
    this.gone = new Promise((over) => {
      const end = (why: string) => {
        this.ended ??= new Error(this.#errors.trim() || why);
        no(this.ended);
        for (const w of this.#waiting.values()) w.no(this.ended);
        this.#waiting.clear();
        over();
      };
      this.child.on("error", (e) => end(e.message));
      this.child.on("close", () => end("the agent has ended"));
    });
  }

  #hear(frame: any) {
    if (frame.type === "response") {
      const w = this.#waiting.get(frame.id);
      if (!w) return;
      this.#waiting.delete(frame.id);
      if (frame.success) w.yes(frame.data);
      else w.no(new Error(frame.error));
      return;
    }
    // Without a screen nobody can be asked, so a question is turned down.
    if (frame.type === "extension_ui_request") {
      this.send({ type: "extension_ui_response", id: frame.id, cancelled: true });
      return;
    }
    if (frame.type === "prompt_result") {
      this.#results.get(frame.id)?.(frame);
      this.#results.delete(frame.id);
    }
    for (const f of this.listeners) f(frame);
  }

  send(line: object) {
    if (this.ended) throw this.ended;
    this.child.stdin!.write(`${JSON.stringify(line)}\n`);
  }

  ask(type: string, fields: object = {}, id = `s${(this.#count += 1)}`): Promise<any> {
    return new Promise((yes, no) => {
      this.#waiting.set(id, { yes, no });
      try {
        this.send({ id, type, ...fields });
      } catch (e) {
        this.#waiting.delete(id);
        no(e as Error);
      }
    });
  }

  /** A prompt, done when the agent has yielded. */
  async turn(type: string, fields: object): Promise<void> {
    const id = `p${(this.#count += 1)}`;
    const result = new Promise<any>((yes) => {
      this.#results.set(id, yes);
      void this.gone.then(() => yes(null));
    });
    const said = await this.ask(type, fields, id);
    if (said?.agentInvoked === false) return;
    const frame = await result;
    if (!frame) throw this.ended;
    if (frame.status === "error") throw new Error(frame.error?.message);
  }

  close(): Promise<void> {
    this.child.stdin!.end();
    return this.gone;
  }
}

export class SessionManager {
  cwd: string;
  words: string[];
  path?: string;

  private constructor(cwd: string, words: string[], path?: string) {
    this.cwd = cwd;
    this.words = words;
    this.path = path;
  }

  /** A new chat that is kept. */
  static create(cwd: string = process.cwd()): SessionManager {
    return new SessionManager(cwd, []);
  }

  static inMemory(cwd: string = process.cwd()): SessionManager {
    return new SessionManager(cwd, ["--fleeting"]);
  }

  static async continueRecent(cwd: string = process.cwd()): Promise<SessionManager> {
    const [recent] = await SessionManager.list(cwd);
    return recent ? SessionManager.open(recent.path, cwd) : SessionManager.create(cwd);
  }

  /** The kept chats of this folder, the newest first. */
  static list(cwd: string = process.cwd()): Promise<{ path: string; title: string }[]> {
    return new Promise((yes, no) => {
      const child = spawn(program(), ["chat", cwd, "--json", "--fleeting"], { cwd });
      let out = "";
      let err = "";
      child.stdout.setEncoding("utf8").on("data", (x) => (out += x));
      child.stderr.setEncoding("utf8").on("data", (x) => (err += x));
      child.on("error", no);
      child.on("close", () => {
        const reply = out
          .split("\n")
          .filter((line) => line.startsWith('{"type":"reply"'))
          .map((line) => JSON.parse(line))[0];
        if (!reply?.ok) return no(new Error(err.trim() || "the chats could not be listed"));
        yes(reply.data.map((c: any) => ({ path: c.chat, title: c.title })));
      });
      child.stdin.end('{"id":"1","get":"chats"}\n');
    });
  }

  static async open(path: string, cwd: string = process.cwd()): Promise<SessionManager> {
    return new SessionManager(cwd, [`--resume=${path}`], path);
  }
}

export class Settings {
  values: Record<string, unknown>;
  private constructor(values: Record<string, unknown>) {
    this.values = values;
  }

  /** Settings for one session, by their dotted names, over those on disk. */
  static isolated(values: Record<string, unknown> = {}): Settings {
    return new Settings(values);
  }

  nested(): object {
    const out: any = {};
    for (const [name, value] of Object.entries(this.values)) {
      const parts = name.split(".");
      const last = parts.pop()!;
      let at = out;
      for (const part of parts) at = at[part] ??= {};
      at[last] = value;
    }
    return out;
  }
}

/** The program keeps the sign-ins itself; nothing of them comes here. */
export class AuthStorage {}

export async function discoverAuthStorage(): Promise<AuthStorage> {
  return new AuthStorage();
}

export class ModelRegistry {
  authStorage: AuthStorage;
  #models: Model[] = [];
  constructor(authStorage: AuthStorage = new AuthStorage()) {
    this.authStorage = authStorage;
  }

  async refresh(): Promise<void> {
    const rpc = new Rpc(["chat", process.cwd(), "--rpc", "--fleeting"], process.cwd());
    await rpc.ready;
    this.#models = (await rpc.ask("get_available_models")).models;
    await rpc.close();
  }

  getAvailable(): Model[] {
    return this.#models;
  }
}

/** Each session is a program of its own, so there is nothing to share. */
export class AgentRegistry {}

export type CreateAgentSessionOptions = {
  cwd?: string;
  sessionManager?: SessionManager;
  authStorage?: AuthStorage;
  modelRegistry?: ModelRegistry;
  settings?: Settings;
  model?: Model;
  modelPattern?: string;
  thinkingLevel?: string;
  toolNames?: string[];
  restrictToolNames?: boolean;
  requireYieldTool?: boolean;
  outputSchema?: object | string;
  outputSchemaMode?: "permissive" | "strict";
  customTools?: CustomTool[];
  enableMCP?: boolean;
  enableLsp?: boolean;
  systemPrompt?: string;
  appendSystemPrompt?: string;
  systemPromptTemplate?: string;
  additionalExtensionPaths?: string[];
  preloadedExtensions?: { extensions: { path: string }[] };
  extensionRoots?: string[];
  disableExtensionDiscovery?: boolean;
  providerSessionId?: string;
  providerPromptCacheKey?: string;
  taskDepth?: number;
  parentTaskPrefix?: string;
  bindProcessState?: boolean;
};

function wordsFor(o: CreateAgentSessionOptions, folder: () => string): string[] {
  const words: string[] = [...(o.sessionManager?.words ?? [])];
  const add = (flag: string, value: unknown) => {
    if (value !== undefined) words.push(flag, String(value));
  };
  add("--model", o.model ? `${o.model.provider}/${o.model.id}` : o.modelPattern);
  add("--think", o.thinkingLevel);
  if (o.restrictToolNames)
    add("--tools", [...(o.toolNames ?? []), ...(o.requireYieldTool ? ["yield"] : [])].join(","));
  const settings = o.settings ? (o.settings.nested() as any) : {};
  if (o.enableMCP === false) settings.mcp = { ...settings.mcp, only: ["none"] };
  if (Object.keys(settings).length > 0) {
    const file = join(folder(), "settings.json");
    writeFileSync(file, JSON.stringify(settings));
    add("--config", file);
  }
  if (o.enableLsp === false) words.push("--no-lsp");
  if (o.outputSchema !== undefined) {
    const schema = o.outputSchema;
    add("--output-schema", typeof schema === "string" ? schema : JSON.stringify(schema));
    add("--output-schema-mode", o.outputSchemaMode);
  }
  add("--system-prompt", o.systemPrompt);
  add("--append-system-prompt", o.appendSystemPrompt);
  add("--system-prompt-template", o.systemPromptTemplate);
  for (const path of [
    ...(o.additionalExtensionPaths ?? []),
    ...(o.preloadedExtensions?.extensions.map((x) => x.path) ?? []),
    ...(o.extensionRoots ?? []),
  ])
    add("-e", resolve(path));
  if (o.disableExtensionDiscovery) words.push("--no-extensions");
  add("--provider-session-id", o.providerSessionId);
  add("--prompt-cache-key", o.providerPromptCacheKey);
  add("--task-depth", o.taskDepth);
  add("--parent-task-prefix", o.parentTaskPrefix);
  if (o.bindProcessState === false) words.push("--no-bind-process-state");
  return words;
}

type Delivery = { deliverAs?: "steer" | "followUp" | "nextTurn" | "aside"; triggerTurn?: boolean };

export class AgentSession {
  #rpc: Rpc;
  #folder: string | null;
  #kept: boolean;
  #state: any = {};
  #next: string[] = [];
  #disposing: Promise<void> | null = null;
  messages: any[] = [];
  isStreaming = false;

  constructor(rpc: Rpc, folder: string | null, kept: boolean) {
    this.#rpc = rpc;
    this.#folder = folder;
    this.#kept = kept;
    rpc.listeners.add((e) => {
      if (e.type === "agent_start") this.isStreaming = true;
      if (e.type === "agent_end") {
        this.isStreaming = false;
        this.messages.push(...(e.messages ?? []));
      }
    });
  }

  async refresh(): Promise<void> {
    this.#state = await this.#rpc.ask("get_state");
    this.messages = (await this.#rpc.ask("get_messages")).messages;
  }

  get sessionId(): string {
    return this.#state.sessionId;
  }

  /** The file of the talk; none for one in memory. */
  get sessionFile(): string | undefined {
    return this.#kept ? this.#state.sessionFile : undefined;
  }

  get model(): Model | undefined {
    return this.#state.model;
  }

  get thinkingLevel(): string {
    return this.#state.thinkingLevel;
  }

  subscribe(listener: (event: AgentSessionEvent) => void): () => void {
    this.#rpc.listeners.add(listener);
    return () => this.#rpc.listeners.delete(listener);
  }

  #with(text: string): string {
    const all = [...this.#next, text].join("\n\n");
    this.#next = [];
    return all;
  }

  async prompt(
    text: string,
    options: { images?: object[]; streamingBehavior?: "steer" | "followUp" } = {},
  ): Promise<void> {
    await this.#rpc.turn("prompt", { message: this.#with(text), ...options });
    await this.refresh();
  }

  async steer(text: string, images?: object[]): Promise<void> {
    await this.#rpc.ask("steer", { message: text, ...(images ? { images } : {}) });
  }

  async followUp(text: string, images?: object[]): Promise<void> {
    await this.#rpc.ask("follow_up", { message: text, ...(images ? { images } : {}) });
  }

  /** An aside and a steer are both taken up at the next step, without a tool cut short. */
  async sendUserMessage(content: string, options: Delivery = {}): Promise<void> {
    if (options.deliverAs === "nextTurn" && !options.triggerTurn) {
      this.#next.push(content);
    } else if (!this.isStreaming) {
      await this.prompt(content);
    } else if (options.deliverAs === "followUp") {
      await this.followUp(content);
    } else {
      await this.steer(content);
    }
  }

  /** Without `triggerTurn` or an aside, an idle session keeps it for its next turn. */
  async sendCustomMessage(
    message: { customType: string; content: string; display?: boolean },
    options: Delivery = {},
  ): Promise<void> {
    const starts = options.triggerTurn || options.deliverAs === "aside";
    if (!this.isStreaming && !starts) this.#next.push(message.content);
    else await this.sendUserMessage(message.content, { ...options, triggerTurn: true });
  }

  async abort(): Promise<void> {
    await this.#rpc.ask("abort");
  }

  async setModel(model: Model): Promise<void> {
    await this.#rpc.ask("set_model", { provider: model.provider, modelId: model.id });
    await this.refresh();
  }

  async setThinkingLevel(level: string): Promise<void> {
    await this.#rpc.ask("set_thinking_level", { level });
    await this.refresh();
  }

  async compact(customInstructions?: string): Promise<unknown> {
    return this.#rpc.ask("compact", customInstructions ? { customInstructions } : {});
  }

  beginDispose(): void {
    this.#next = [];
  }

  dispose(): Promise<void> {
    this.#disposing ??= this.#rpc.close().then(() => {
      if (this.#folder) rmSync(this.#folder, { recursive: true, force: true });
    });
    return this.#disposing;
  }
}

export async function createAgentSession(
  options: CreateAgentSessionOptions = {},
): Promise<{ session: AgentSession; modelFallbackMessage?: string }> {
  const cwd = resolve(options.cwd ?? options.sessionManager?.cwd ?? process.cwd());
  let folder: string | null = null;
  const words = wordsFor(options, () => (folder ??= mkdtempSync(join(tmpdir(), "agent-sdk-"))));
  const rpc = new Rpc(["chat", cwd, "--rpc", ...words], cwd);
  await rpc.ready;
  const session = new AgentSession(rpc, folder, !words.includes("--fleeting"));
  const tools = [...(options.customTools ?? [])];
  if (options.requireYieldTool)
    tools.push({
      name: "yield",
      description: "Hand in the result of the task. Call it once, when the work is done.",
      parameters: { type: "object", properties: { data: {} }, required: ["data"] },
      execute: () => "received",
    });
  if (tools.length > 0) {
    rpc.listeners.add((frame) => {
      if (frame.type !== "host_tool_call") return;
      void run(rpc, tools, frame);
    });
    await rpc.ask("set_host_tools", {
      tools: tools.map(({ name, label, description, parameters }) => ({
        name,
        label,
        description,
        parameters,
      })),
    });
  }
  await session.refresh();
  return { session };
}

async function run(rpc: Rpc, tools: CustomTool[], frame: any): Promise<void> {
  let result: any;
  let isError = false;
  try {
    const tool = tools.find((t) => t.name === frame.toolName)!;
    result = await tool.execute(frame.toolCallId, frame.arguments);
  } catch (error) {
    result = String((error as Error)?.message || error);
    isError = true;
  }
  if (!result?.content)
    result = {
      content: [
        {
          type: "text",
          text: typeof result === "string" ? result : (JSON.stringify(result) ?? "done"),
        },
      ],
    };
  if (!rpc.ended) rpc.send({ type: "host_tool_result", id: frame.id, result, isError });
}
