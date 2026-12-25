// Drives `agent chat --json` from a program. No dependencies; Node 23.6 or
// newer, or Bun, runs this file as it is.
import { type ChildProcess, spawn } from "node:child_process";
import { createInterface } from "node:readline";

/** Something that happened: `text`, `thought`, `tool`, `result`, `note`, ... */
export type AgentEvent = { type: string; text: string; [more: string]: unknown };
export type Answer = { text: string; ok: boolean; cost: number; why?: string };
export type Picture = { type: string; data: string };
export type Question = { id: string; kind: string; text: string; choices: string[] };
export type State = {
  chat: string;
  title: string;
  dir: string;
  engine: string;
  model: string;
  think: string;
  network: string;
  plan: boolean;
  turns: number;
  used: number;
  room: number;
  cost: number;
  budget: number;
  goal: string;
  loop: { ask: string; left: number; every: number } | null;
  jobs: string[];
};
export type Tool = {
  description: string;
  /** A JSON schema of what it takes. */
  input?: object;
  /** It only looks, so plan mode may use it too. */
  looks?: boolean;
  run: (input: any) => unknown;
};
export type Options = {
  dir?: string;
  program?: string;
  /** Further words for `agent chat`, such as `["--model", "m"]`. */
  args?: string[];
  env?: Record<string, string | undefined>;
  tools?: Record<string, Tool>;
  /** Answers `y`, `n`, `a` to leave (`kind` is `allow`), else what is asked. */
  question?: (q: Question) => string | Promise<string>;
};

export class AgentError extends Error {}

type Waiting = { yes: (x: any) => void; no: (e: Error) => void; notes: string[] };

export class Agent {
  /** The chat's name; `resume` takes it up again. */
  chat = "";
  #child: ChildProcess;
  #opts: Options;
  #waiting = new Map<string, Waiting>();
  #listeners = new Set<(e: AgentEvent) => void>();
  #tools: Record<string, Tool> = {};
  #count = 0;
  #errors = "";
  #ended: Error | null = null;
  #gone: Promise<number>;
  #begun!: { yes: () => void; no: (e: Error) => void };

  private constructor(opts: Options) {
    this.#opts = opts;
    const words = ["chat", opts.dir ?? ".", "--json", ...(opts.args ?? [])];
    this.#child = spawn(opts.program ?? "agent", words, {
      env: { ...process.env, ...opts.env },
      stdio: ["pipe", "pipe", "pipe"],
    });
    this.#child.stderr!.setEncoding("utf8").on("data", (x: string) => {
      this.#errors = (this.#errors + x).slice(-4000);
    });
    this.#child.stdin!.on("error", () => {});
    const lines = createInterface({ input: this.#child.stdout! });
    lines.on("line", (line) => this.#hear(JSON.parse(line)));
    this.#gone = new Promise((yes) => {
      const over = (code: number, why: string) => {
        this.#ended ??= new AgentError(this.#errors.trim() || why);
        this.#begun.no(this.#ended);
        for (const w of this.#waiting.values()) w.no(this.#ended);
        this.#waiting.clear();
        yes(code);
      };
      this.#child.on("error", (e) => over(127, e.message));
      this.#child.on("close", (code) => over(code ?? 1, "the agent has ended"));
    });
  }

  static async start(opts: Options = {}): Promise<Agent> {
    const a = new Agent(opts);
    await new Promise<void>((yes, no) => {
      a.#begun = { yes, no };
    });
    if (opts.tools) await a.lend(opts.tools);
    return a;
  }

  /** Asks, and gives back the whole answer. */
  prompt(text: string, more: { images?: Picture[] } = {}): Promise<Answer> {
    return this.#ask({ say: text, ...more });
  }

  /** Says something while it works, which it then takes into account. */
  steer(text: string): void {
    this.#send({ steer: text });
  }

  stop(): void {
    this.#send({ stop: true });
  }

  /** One of the chat's commands, such as `/model NAME`; gives back what it said. */
  command(line: string): Promise<string> {
    return this.#ask({ do: line });
  }

  /** Runs a command in the folder, with the limits of the chat. The model does not see it. */
  run(command: string): Promise<{ code: number; text: string; note: string }> {
    return this.#ask({ run: command });
  }

  get(what: "state"): Promise<State>;
  get(what: "talk"): Promise<{ asked: string; said: string }[]>;
  get(what: "models"): Promise<string[]>;
  get(what: "chats"): Promise<{ chat: string; title: string }[]>;
  get(what: "commands"): Promise<{ name: string; about: string; kind: string }[]>;
  get(what: "messages" | "tools"): Promise<any[]>;
  get(what: string): Promise<any> {
    return this.#ask({ get: what });
  }

  /** Lends it tools that this program does. They take the place of those before. */
  async lend(tools: Record<string, Tool>): Promise<void> {
    const list = Object.entries(tools).map(([name, t]) => ({
      name,
      description: t.description,
      input: t.input,
      looks: t.looks,
    }));
    await this.#ask({ tools: list });
    this.#tools = tools;
  }

  // omp's RpcClient names for what the above already does.

  /** Asked once what it is at is done. */
  followUp(text: string, more: { images?: Picture[] } = {}): Promise<Answer> {
    return this.prompt(text, more);
  }

  abort(): void {
    this.stop();
  }

  abortAndPrompt(text: string, more: { images?: Picture[] } = {}): Promise<Answer> {
    this.stop();
    return this.prompt(text, more);
  }

  getState(): Promise<State> {
    return this.get("state");
  }

  getMessages(): Promise<any[]> {
    return this.get("messages");
  }

  getAvailableModels(): Promise<string[]> {
    return this.get("models");
  }

  getAvailableCommands(): Promise<{ name: string; about: string; kind: string }[]> {
    return this.get("commands");
  }

  async getLastAssistantText(): Promise<string | null> {
    const said = (await this.get("messages")).findLast((m) => m.role === "assistant");
    return said?.content ?? null;
  }

  /** Forgets what was said; the chat keeps its name. */
  async newSession(): Promise<void> {
    await this.command("/new");
  }

  compact(instructions = ""): Promise<string> {
    return this.command(`/compact ${instructions}`.trim());
  }

  async setModel(model: string): Promise<void> {
    await this.command(`/model ${model}`);
  }

  async setThinkingLevel(level: string): Promise<void> {
    await this.command(`/think ${level}`);
  }

  async setSessionName(name: string): Promise<void> {
    await this.command(`/name ${name}`);
  }

  /** Goes on with another chat, by its number or name. */
  async switchSession(chat: string): Promise<void> {
    await this.command(`/resume ${chat}`);
  }

  /** Copies the chat and goes on in the copy. */
  async fork(): Promise<void> {
    await this.command("/fork");
  }

  /** A new chat that starts from a summary of this one. */
  handoff(instructions = ""): Promise<string> {
    return this.command(`/handoff ${instructions}`.trim());
  }

  /** The next model of `chat.cycle`. */
  async cycleModel(): Promise<void> {
    await this.command("/model next");
  }

  async setFastMode(enabled: boolean): Promise<void> {
    await this.command(enabled ? "/fast" : "/normal");
  }

  async setSlowMode(enabled: boolean): Promise<void> {
    await this.command(enabled ? "/slow" : "/normal");
  }

  /** What this chat used. */
  getSessionStats(): Promise<string> {
    return this.command("/usage");
  }

  bash(command: string): Promise<{ code: number; text: string; note: string }> {
    return this.run(command);
  }

  /** Writes the chat to a `.md` or `.html` file. */
  async exportHtml(path: string): Promise<void> {
    await this.command(`/export ${path}`);
  }

  /** Hears all that happens; gives back a function that ends it. */
  on(listener: (e: AgentEvent) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  /** Ends the chat; it stays on disk. Gives back the exit code. */
  close(): Promise<number> {
    this.#ended ??= new AgentError("the chat is closed");
    this.#child.stdin!.end();
    return this.#gone;
  }

  #send(line: object): void {
    if (this.#ended) throw this.#ended;
    this.#child.stdin!.write(`${JSON.stringify(line)}\n`);
  }

  #ask(line: object): Promise<any> {
    const id = `r${(this.#count += 1)}`;
    return new Promise((yes, no) => {
      this.#waiting.set(id, { yes, no, notes: [] });
      try {
        this.#send({ id, ...line });
      } catch (e) {
        this.#waiting.delete(id);
        no(e as Error);
      }
    });
  }

  #hear(e: AgentEvent): void {
    for (const f of this.#listeners) f(e);
    if (e.type === "chat") {
      this.chat = e.text;
      this.#begun.yes();
      // Another chat does not know them yet.
      if (this.#waiting.size > 0 && Object.keys(this.#tools).length > 0)
        void this.lend(this.#tools).catch(() => {});
    }
    // Requests are answered in order, so a note belongs to the first of them.
    if (e.type === "note") this.#waiting.values().next().value?.notes.push(e.text);
    if (e.type === "question") void this.#question(e as unknown as Question);
    if (e.type === "call") void this.#call(e as any);
    if (e.type !== "done" && e.type !== "reply") return;
    const w = this.#waiting.get(e.id as string);
    if (!w) return;
    this.#waiting.delete(e.id as string);
    if (e.type === "done")
      w.yes({ text: e.text, ok: e.ok, cost: e.cost, ...(e.why ? { why: e.why } : {}) });
    else if (e.ok) w.yes(e.data ?? w.notes.join("\n"));
    else w.no(new AgentError(e.text));
  }

  async #question(q: Question): Promise<void> {
    // Without anybody to ask, leave is not given.
    let answer = q.kind === "allow" ? "n" : "";
    try {
      answer = (await this.#opts.question?.(q)) ?? answer;
    } finally {
      if (!this.#ended) this.#send({ id: q.id, answer });
    }
  }

  async #call(e: { id: string; text: string; input: unknown }): Promise<void> {
    let said: object;
    try {
      const got = await this.#tools[e.text]!.run(e.input);
      said = { answer: typeof got === "string" ? got : (JSON.stringify(got) ?? "done") };
    } catch (x) {
      said = { answer: "", error: String((x as Error)?.message || x) };
    }
    if (!this.#ended) this.#send({ id: e.id, ...said });
  }
}
