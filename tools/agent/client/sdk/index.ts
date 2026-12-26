// The names of omp's SDK (createAgentSession, SessionManager, Settings,
// ModelRegistry, ...) over our program: a session is `agent chat --rpc` as a
// child, and its events are the frames of omp's RPC protocol, which are the
// SDK's events. No dependencies; Node 23.6 or newer, or Bun, runs it as it is.
//
// What differs from the package in one process: each session is a program of its
// own, so objects are not shared with it. Tools of your own are lent to it
// (`customTools`). Inline extension factories run here and are answered from
// there (shim.mjs). Without a UI context, nothing is approved that the program
// would have asked about, unless the settings allow it.
import { type ChildProcess, spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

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
  #busy = 0;
  ended: Error | null = null;
  gone: Promise<void>;
  ready: Promise<void>;

  ui: any = null;

  constructor(words: string[], cwd: string, env: Record<string, string> = {}) {
    const all = { ...process.env, ...env };
    this.child = spawn(program(), words, { cwd, env: all, stdio: ["pipe", "pipe", "pipe"] });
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
      if (frame.type === "ready") {
        this.#refs();
        yes();
      } else this.#hear(frame);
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

  /**
   * The program keeps the script going only while something of it is awaited, as
   * a session of omp's, which is in the script, does.
   */
  #refs() {
    const way = this.#busy > 0 ? "ref" : "unref";
    this.child[way]();
    for (const pipe of this.child.stdio) (pipe as any)?.[way]?.();
  }

  async held<T>(work: () => Promise<T>): Promise<T> {
    this.#busy += 1;
    this.#refs();
    try {
      return await work();
    } finally {
      this.#busy -= 1;
      this.#refs();
    }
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
    if (frame.type === "extension_ui_request") {
      void this.#dialog(frame);
      return;
    }
    if (frame.type === "prompt_result") {
      this.#results.get(frame.id)?.(frame);
      this.#results.delete(frame.id);
    }
    for (const f of this.listeners) f(frame);
  }

  /** A question goes to the host's UI; without one it is turned down. */
  async #dialog(frame: any): Promise<void> {
    if (frame.method !== "select" && frame.method !== "input") return;
    let value: unknown;
    try {
      if (frame.method === "select") value = await this.ui?.select?.(frame.title, frame.options);
      else value = await this.ui?.input?.(frame.title);
    } catch {
      value = undefined;
    }
    const answer = value === undefined ? { cancelled: true } : { value };
    if (!this.ended) this.send({ type: "extension_ui_response", id: frame.id, ...answer });
  }

  send(line: object) {
    if (this.ended) throw this.ended;
    this.child.stdin!.write(`${JSON.stringify(line)}\n`);
  }

  ask(type: string, fields: object = {}, id = `s${(this.#count += 1)}`): Promise<any> {
    return this.held(
      () =>
        new Promise((yes, no) => {
          this.#waiting.set(id, { yes, no });
          try {
            this.send({ id, type, ...fields });
          } catch (e) {
            this.#waiting.delete(id);
            no(e as Error);
          }
        }),
    );
  }

  /** A prompt, done when the agent has yielded. */
  turn(type: string, fields: object): Promise<void> {
    return this.held(() => this.#turn(type, fields));
  }

  async #turn(type: string, fields: object): Promise<void> {
    const id = `p${(this.#count += 1)}`;
    const result = new Promise<any>((yes) => {
      this.#results.set(id, yes);
      void this.gone.then(() => yes(null));
    });
    const said = await this.ask(type, fields, id);
    if (said?.agentInvoked === false) return;
    const frame = await result;
    if (!frame) throw this.ended;
    if (frame.status === "error") throw new Error(frame.error?.message || JSON.stringify(frame));
  }

  close(): Promise<void> {
    return this.held(() => {
      this.child.stdin!.end();
      return this.gone;
    });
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
  extensions?: ExtensionFactory[];
  eventBus?: EventEmitter;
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

export type ExtensionFactory = (pi: any) => unknown;

/** The other end of shim.mjs: the factories live here. */
class Bridge {
  server: Server;
  socket: Socket | null = null;
  hello: Promise<{ schemas: string }>;
  #asks = new Map<number, { yes: (x: any) => void; no: (e: Error) => void }>();
  #count = 0;
  #handlers = new Map<string, ((event: any, ctx: any) => unknown)[]>();
  #tools = new Map<string, any>();
  #commands = new Map<string, any>();

  private constructor(server: Server) {
    this.server = server;
    this.hello = new Promise((yes) => {
      server.on("connection", (socket) => {
        // Only an answer awaited from it keeps the script going (`ask`).
        socket.unref();
        this.socket = socket;
        socket.on("error", () => {});
        createInterface({ input: socket }).on("line", (line) => {
          const m = JSON.parse(line);
          if (m.hello) yes(m.hello);
          else if (m.ask) this.#answered(m);
          else void this.#called(m);
        });
      });
    });
  }

  static async listen(path: string): Promise<Bridge> {
    const server = createServer();
    await new Promise<void>((yes, no) => server.once("error", no).listen(path, yes));
    server.unref();
    return new Bridge(server);
  }

  #send(line: object) {
    this.socket?.write(`${JSON.stringify(line)}\n`);
  }

  /** Has the program's side do `method`, during the call `during` if it is one. */
  ask(method: string, args: unknown[] = [], during?: number): Promise<any> {
    return new Promise((yes, no) => {
      const ask = (this.#count += 1);
      this.#asks.set(ask, { yes, no });
      // Kept going for the answer, which the chat's own pipes may not be waiting for.
      this.socket?.ref();
      this.#send({ ask, in: during, method, args });
    });
  }

  #answered(m: any) {
    const w = this.#asks.get(m.ask);
    this.#asks.delete(m.ask);
    if (this.#asks.size === 0) this.socket?.unref();
    if (m.error !== undefined) w?.no(new Error(m.error));
    else w?.yes(m.value);
  }

  /** What `ctx` is in a call: what was told of it here, the rest asked there. */
  #context(m: any) {
    const far = (prefix: string, near: object) =>
      new Proxy(near as any, {
        get: (at, name) =>
          typeof name !== "string" || name === "then" || name in at
            ? at[name]
            : (...args: unknown[]) => this.ask(`${prefix}${name}`, args, m.id),
      });
    return far("ctx.", { cwd: m.cwd, hasUI: m.hasUI, ui: far("ui.", {}) });
  }

  async #called(m: any): Promise<void> {
    const ctx = this.#context(m);
    try {
      let result: unknown;
      if (m.kind === "tool") {
        const update = (u: unknown) => this.#send({ id: m.id, update: u });
        result = await this.#tools
          .get(m.name)
          .execute(m.args.id, m.args.params, undefined, update, ctx);
      } else if (m.kind === "command") {
        result = await this.#commands.get(m.name).handler(m.args, ctx);
      } else {
        // The first handler that has something to say is heard.
        for (const handler of this.#handlers.get(m.name) ?? []) {
          result = await handler(m.args, ctx);
          if (result !== undefined) break;
        }
      }
      this.#send({ id: m.id, result: result ?? null });
    } catch (error) {
      this.#send({ id: m.id, error: String((error as Error)?.message || error) });
    }
  }

  /** Runs the factories, and tells the program what they registered. */
  async load(factories: ExtensionFactory[], schemas: string, events: EventEmitter) {
    const code = `${schemas}\nexport { z, Type, StringEnum, schema };`;
    const lib = await import(`data:text/javascript,${encodeURIComponent(code)}`);
    const near: any = {
      zod: lib.z,
      typebox: { Type: lib.Type },
      StringEnum: lib.StringEnum,
      events,
      on: (name: string, handler: any) =>
        this.#handlers.set(name, [...(this.#handlers.get(name) ?? []), handler]),
      registerTool: (tool: any) => this.#tools.set(tool.name, tool),
      registerCommand: (name: string, command: any) => this.#commands.set(name, command),
    };
    const pi = new Proxy(near, {
      get: (at, name) =>
        typeof name !== "string" || name === "then" || name in at
          ? at[name]
          : (...args: unknown[]) => this.ask(name, args),
    });
    for (const factory of factories) await factory(pi);
    this.#send({
      setup: {
        events: [...this.#handlers.keys()],
        tools: [...this.#tools.values()].map(({ parameters, ...t }) => ({
          ...t,
          parameters: lib.schema(parameters),
        })),
        commands: [...this.#commands].map(([name, c]) => ({ name, description: c.description })),
      },
    });
  }

  close() {
    for (const w of this.#asks.values()) w.no(new Error("the session has ended"));
    this.#asks.clear();
    this.socket?.destroy();
    this.server.close();
  }
}

type Delivery = { deliverAs?: "steer" | "followUp" | "nextTurn" | "aside"; triggerTurn?: boolean };

export class AgentSession {
  #rpc: Rpc;
  #folder: string;
  #bridge: Bridge;
  #customTools: CustomTool[] = [];
  #active: string[] = [];
  #all: string[] = [];
  #kept: boolean;
  #state: any = {};
  #next: string[] = [];
  #disposing: Promise<void> | null = null;
  messages: any[] = [];
  isStreaming = false;

  constructor(rpc: Rpc, folder: string, bridge: Bridge, kept: boolean) {
    this.#rpc = rpc;
    this.#folder = folder;
    this.#bridge = bridge;
    this.#kept = kept;
    rpc.listeners.add((e) => {
      if (e.type === "agent_start") this.isStreaming = true;
      if (e.type === "agent_end") {
        this.isStreaming = false;
        this.messages.push(...(e.messages ?? []));
      }
      if (e.type === "host_tool_call") void run(rpc, this.#customTools, e);
    });
  }

  /** Lends the program these tools, in place of those lent before. */
  async lend(tools: CustomTool[]): Promise<void> {
    this.#customTools = tools;
    await this.#rpc.ask("set_host_tools", {
      tools: tools.map(({ name, label, description, parameters }) => ({
        name,
        label,
        description,
        parameters,
      })),
    });
  }

  async refresh(): Promise<void> {
    this.#state = await this.#rpc.ask("get_state");
    this.messages = (await this.#rpc.ask("get_messages")).messages;
    this.#active = await this.#bridge.ask("getActiveTools");
    this.#all = (await this.#bridge.ask("getAllTools")).map((t: any) => t.name ?? t);
  }

  getActiveToolNames(): string[] {
    return this.#active;
  }

  getAllToolNames(): string[] {
    return this.#all;
  }

  async setActiveToolsByName(names: string[]): Promise<void> {
    await this.#bridge.ask("setActiveTools", [names]);
    await this.refresh();
  }

  /** Tools of MCP servers the caller holds are lent like its own. */
  async refreshMCPTools(mcpTools: CustomTool[]): Promise<void> {
    const own = this.#customTools.filter((t) => !t.name.startsWith("mcp__"));
    await this.lend([...own, ...mcpTools]);
    await this.refresh();
  }

  get isRunActive(): boolean {
    return this.isStreaming;
  }

  waitForRunEnd(): Promise<void> {
    if (!this.isStreaming) return Promise.resolve();
    return new Promise((yes) => {
      const off = this.subscribe((e) => {
        if (e.type !== "agent_end") return;
        off();
        yes();
      });
    });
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
      this.#bridge.close();
      rmSync(this.#folder, { recursive: true, force: true });
    });
    return this.#disposing;
  }
}

export type CreateAgentSessionResult = {
  session: AgentSession;
  extensionsResult: { extensions: { path: string }[]; errors: { path: string; error: string }[] };
  setToolUIContext: (uiContext: any, hasUI: boolean) => void;
  eventBus: EventEmitter;
  startBackgroundModelDiscovery: () => Promise<void>;
  modelFallbackMessage?: string;
};

const SHIM = fileURLToPath(new URL("./shim.mjs", import.meta.url));

export async function createAgentSession(
  options: CreateAgentSessionOptions = {},
): Promise<CreateAgentSessionResult> {
  const cwd = resolve(options.cwd ?? options.sessionManager?.cwd ?? process.cwd());
  const folder = mkdtempSync(join(tmpdir(), "agent-sdk-"));
  const socket = join(folder, "s");
  const bridge = await Bridge.listen(socket);
  const words = wordsFor(options, () => folder);
  const eventBus = options.eventBus ?? new EventEmitter();
  const rpc = new Rpc(["chat", cwd, "--rpc", ...words, "-e", SHIM], cwd, {
    AGENT_SDK_SOCKET: socket,
  });
  // Kept going until the session is made: not all of the way there is one command.
  return rpc.held(async () => {
    try {
      const hello = await Promise.race([bridge.hello, rpc.ready.then(() => null)]);
      if (!hello) throw new Error("the program did not load the SDK's extension");
      await bridge.load(options.extensions ?? [], hello.schemas, eventBus);
      await rpc.ready;
      const session = new AgentSession(rpc, folder, bridge, !words.includes("--fleeting"));
      const tools = [...(options.customTools ?? [])];
      if (options.requireYieldTool)
        tools.push({
          name: "yield",
          description: "Hand in the result of the task. Call it once, when the work is done.",
          parameters: { type: "object", properties: { data: {} }, required: ["data"] },
          execute: () => "received",
        });
      if (tools.length > 0) await session.lend(tools);
      await session.refresh();
      const found = await rpc.ask("get_discovery");
      return {
        session,
        extensionsResult: loadedIn(found),
        setToolUIContext: (uiContext, hasUI) => {
          rpc.ui = hasUI ? uiContext : null;
        },
        eventBus,
        // The program asks the providers for their models when they are wanted.
        startBackgroundModelDiscovery: async () => {
          await rpc.ask("get_available_models");
        },
      };
    } catch (error) {
      bridge.close();
      await rpc.close();
      rmSync(folder, { recursive: true, force: true });
      throw error;
    }
  });
}

const loadedIn = (found: any) => ({
  extensions: (found.extensions as string[])
    .filter((path) => path !== SHIM)
    .map((path) => ({ path })),
  errors: (found.failed as string[]).map((path) => ({ path, error: "it did not load" })),
});

/** What a chat of the folder finds to go by, asked of one that is not kept. */
async function found(cwd: string): Promise<any> {
  const rpc = new Rpc(["chat", resolve(cwd), "--rpc", "--fleeting"], resolve(cwd));
  await rpc.ready;
  const data = await rpc.ask("get_discovery");
  await rpc.close();
  return data;
}

export async function discoverExtensions(cwd: string = process.cwd()) {
  return loadedIn(await found(cwd));
}

export async function discoverSkills(cwd: string = process.cwd()) {
  return { skills: (await found(cwd)).skills, warnings: [] as string[] };
}

export async function discoverContextFiles(cwd: string = process.cwd()) {
  return (await found(cwd)).contextFiles as { path: string; content: string }[];
}

/** Templates and slash commands are one kind of file here. */
export async function discoverPromptTemplates(cwd: string = process.cwd()) {
  return (await found(cwd)).prompts as { name: string; description: string; content: string }[];
}

export const discoverSlashCommands = discoverPromptTemplates;

export async function discoverCustomTSCommands(cwd: string = process.cwd()) {
  const all = loadedIn(await found(cwd));
  return {
    commands: all.extensions.filter((x) => /[/\\]commands[/\\]/.test(x.path)),
    errors: all.errors,
  };
}

export async function discoverMCPServers(cwd: string = process.cwd()) {
  return { servers: (await found(cwd)).mcpServers as string[] };
}

export async function buildSystemPrompt(options: { cwd?: string } = {}) {
  return { systemPrompt: [(await found(options.cwd ?? process.cwd())).systemPrompt as string] };
}

export type Tool = {
  name: string;
  description: string;
  parameters: object;
  execute: (toolCallId: string, params: object) => Promise<any>;
};

/** Our tools for one folder, served by `agent tools` as an MCP server. */
class ToolServer {
  #child: ChildProcess;
  #waiting = new Map<number, (x: any) => void>();
  #count = 0;
  #folder = mkdtempSync(join(tmpdir(), "agent-tools-"));

  constructor(cwd: string) {
    const words = [
      "tools",
      "--root",
      cwd,
      "--scratch",
      this.#folder,
      "--log",
      join(this.#folder, "log"),
    ];
    this.#child = spawn(program(), words, { cwd, stdio: ["pipe", "pipe", "ignore"] });
    this.#child.stdin!.on("error", () => {});
    createInterface({ input: this.#child.stdout! }).on("line", (line) => {
      const m = JSON.parse(line);
      this.#waiting.get(m.id)?.(m);
      this.#waiting.delete(m.id);
      if (this.#waiting.size === 0) this.#hold(false);
    });
    this.#child.on("close", () => {
      for (const done of this.#waiting.values()) done({ error: { message: "the tools ended" } });
      rmSync(this.#folder, { recursive: true, force: true });
    });
  }

  /** The child keeps the caller's process alive only while it is asked. */
  #hold(on: boolean) {
    for (const x of [this.#child, this.#child.stdin, this.#child.stdout] as any[])
      x?.[on ? "ref" : "unref"]?.();
  }

  ask(method: string, params: object = {}): Promise<any> {
    return new Promise((yes, no) => {
      const id = (this.#count += 1);
      this.#waiting.set(id, (m) => (m.error ? no(new Error(m.error.message)) : yes(m.result)));
      this.#hold(true);
      this.#child.stdin!.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    });
  }
}

const servers = new Map<string, Promise<Tool[]>>();

/** Every built-in tool of a folder; `names` keeps only those. */
export function createTools(session: { cwd?: string } = {}, names?: string[]): Promise<Tool[]> {
  const cwd = resolve(session.cwd ?? process.cwd());
  let all = servers.get(cwd);
  if (!all) {
    const server = new ToolServer(cwd);
    all = server.ask("tools/list").then((listed) =>
      listed.tools.map((t: any) => ({
        name: t.name,
        description: t.description,
        parameters: t.inputSchema,
        execute: (_toolCallId: string, params: object) =>
          server.ask("tools/call", { name: t.name, arguments: params }),
      })),
    );
    servers.set(cwd, all);
  }
  return all.then((tools) => (names ? tools.filter((t) => names.includes(t.name)) : tools));
}

/** omp's names for the built-ins a program can make one by one. */
export const BUILTIN_TOOLS: Record<string, (session: { cwd?: string }) => Promise<Tool | null>> =
  Object.fromEntries(
    Object.entries({
      read: "read",
      bash: "bash",
      edit: "edit",
      write: "write",
      grep: "code_grep",
      glob: "glob",
    }).map(([omp, ours]) => [
      omp,
      async (session) => (await createTools(session, [ours]))[0] ?? null,
    ]),
  );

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
