// Our package of omp's SDK names (client/sdk), driven by programs written as the
// examples of omp's sdk.md are, with only the package's name our own.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

async function program(l, name, source) {
  const at = join(l.root, name);
  mkdirSync(join(at, "node_modules"), { recursive: true });
  symlinkSync(join(import.meta.dirname, "client", "sdk"), join(at, "node_modules", "agent-sdk"));
  writeFileSync(join(at, "main.mts"), source);
  const child = spawn(process.execPath, [join(at, "main.mts")], {
    cwd: l.src,
    env: { ...l.env, AGENT_PROGRAM: BIN },
  });
  let out = "";
  let err = "";
  child.stdout.on("data", (x) => (out += x));
  child.stderr.on("data", (x) => (err += x));
  const [code] = await once(child, "close");
  assert.equal(code, 0, err);
  return out;
}

const configured = async (t, steps) => {
  const l = await lab(t, steps);
  const file = join(l.root, "config", "config.json");
  mkdirSync(join(l.root, "config"), { recursive: true });
  let set = {};
  try {
    set = JSON.parse(readFileSync(file, "utf8"));
  } catch {}
  writeFileSync(
    file,
    JSON.stringify({
      ...set,
      chat: { ...set.chat, model: "here/m" },
      providers: { here: { url: l.url } },
    }),
  );
  return l;
};

test("the quick start of the SDK runs, and a chat is listed and opened again", async (t) => {
  const l = await configured(t, [{ say: "three bullets" }, { say: "again" }]);
  const out = await program(
    l,
    "quick",
    `import { createAgentSession, SessionManager } from "agent-sdk";

const { session, modelFallbackMessage } = await createAgentSession();
if (modelFallbackMessage) process.stderr.write(modelFallbackMessage);
const unsubscribe = session.subscribe((event) => {
  if (event.type === "message_update" && event.assistantMessageEvent.type === "text_delta") {
    process.stdout.write(event.assistantMessageEvent.delta);
  }
});
await session.prompt("Summarize this repository in 3 bullets.");
unsubscribe();
console.log("|" + Boolean(session.sessionFile));
await session.dispose();

const listed = await SessionManager.list(process.cwd());
const opened = listed[0] ? await SessionManager.open(listed[0].path) : null;
const next = await createAgentSession({ sessionManager: opened! });
await next.session.prompt("and");
console.log(next.session.messages.length);
await next.session.dispose();
`,
  );
  assert.equal(out, "three bullets|true\n4\n");
});

test("a script that never disposes ends, as omp's examples do", async (t) => {
  const l = await configured(t, []);
  const out = await program(
    l,
    "left",
    `import { createAgentSession, SessionManager } from "agent-sdk";
const { session } = await createAgentSession({ sessionManager: SessionManager.inMemory() });
console.log(session.sessionFile);
`,
  );
  assert.equal(out, "undefined\n");
});

test("the controlled embed: models, settings, a restricted tool set and a tool of its own", async (t) => {
  const l = await configured(t, [{ calls: [["yield", { data: 7 }]] }, { say: "done" }]);
  const out = await program(
    l,
    "embed",
    `import {
  createAgentSession,
  discoverAuthStorage,
  ModelRegistry,
  SessionManager,
  Settings,
} from "agent-sdk";

const authStorage = await discoverAuthStorage();
const modelRegistry = new ModelRegistry(authStorage);
await modelRegistry.refresh();
const settings = Settings.isolated({ "compaction.enabled": true, "retry.enabled": true });
const { session } = await createAgentSession({
  authStorage,
  modelRegistry,
  settings,
  sessionManager: SessionManager.inMemory(),
  toolNames: ["read", "grep", "glob", "edit", "write"],
  restrictToolNames: true,
  requireYieldTool: true,
  enableMCP: false,
  enableLsp: true,
});
const seen: string[] = [];
session.subscribe((event) => seen.push(event.type));
await session.sendCustomMessage({ customType: "note", content: "REMEMBER THIS" });
await session.prompt("Find all TODO comments in this repo.");
console.log(Boolean(session.sessionFile), seen.includes("agent_end"), modelRegistry.getAvailable().length > 0);
await session.dispose();
`,
  );
  assert.equal(out, "false true true\n");
  const offered = l.asked.at(-2).body.tools.map((x) => x.name ?? x.function.name);
  assert.ok(offered.includes("yield") && !offered.includes("bash"), offered.join(" "));
  assert.match(JSON.stringify(l.asked.at(-2).body.messages), /REMEMBER THIS/u);
});

test("extensions loaded early are named by their files, and a message can be set aside", async (t) => {
  const l = await configured(t, [{ say: "ok" }]);
  writeFileSync(
    join(l.src, "greet.mjs"),
    'export default (pi) => { pi.registerTool({ name: "greet", description: "Greets", parameters: pi.zod.object({}), execute: async () => ({ content: [{ type: "text", text: "hi" }] }) }); };\n',
  );
  await program(
    l,
    "extensions",
    `import { createAgentSession, SessionManager } from "agent-sdk";

const { session } = await createAgentSession({
  sessionManager: SessionManager.inMemory(),
  preloadedExtensions: { extensions: [{ path: "greet.mjs" }] },
  disableExtensionDiscovery: true,
});
await session.sendUserMessage("BY THE WAY", { deliverAs: "nextTurn" });
await session.prompt("hello");
await session.dispose();
`,
  );
  const offered = l.asked[0].body.tools.map((x) => x.name ?? x.function.name);
  assert.ok(offered.includes("greet"), offered.join(" "));
  assert.match(JSON.stringify(l.asked[0].body.messages), /BY THE WAY/u);
});

/** Every name omp's manual (sdk.md) says the package gives. */
const ROOT = [
  "createAgentSession",
  "SessionManager",
  "Settings",
  "AuthStorage",
  "ModelRegistry",
  "AgentRegistry",
  "discoverAuthStorage",
  "discoverExtensions",
  "discoverSkills",
  "discoverContextFiles",
  "discoverPromptTemplates",
  "discoverSlashCommands",
  "discoverCustomTSCommands",
  "discoverMCPServers",
  "createTools",
  "BUILTIN_TOOLS",
  "buildSystemPrompt",
];
/** And those of the narrower `/sdk`, which lacks three of them. */
const NOT_IN_SDK = ["SessionManager", "AuthStorage", "ModelRegistry"];

test("every name of omp's sdk.md is there, and the discovery ones find things", async (t) => {
  const l = await configured(t, []);
  writeFileSync(join(l.src, "AGENTS.md"), "Tabs, not spaces.\n");
  mkdirSync(join(l.src, ".agent", "commands"), { recursive: true });
  writeFileSync(
    join(l.src, ".agent", "commands", "greet.md"),
    "---\ndescription: Says hello\n---\nSay hello to $1.\n",
  );
  mkdirSync(join(l.src, ".agent", "skills", "tidy"), { recursive: true });
  writeFileSync(
    join(l.src, ".agent", "skills", "tidy", "SKILL.md"),
    "---\nname: tidy\ndescription: How to tidy\n---\nSweep.\n",
  );
  const out = await program(
    l,
    "names",
    `import * as root from "agent-sdk";
import * as sdk from "agent-sdk/sdk";

const missing = ${JSON.stringify(ROOT)}.filter((n) => root[n] === undefined);
const inSdk = ${JSON.stringify(ROOT.filter((n) => !NOT_IN_SDK.includes(n)))}.filter((n) => sdk[n] === undefined);
const extra = ${JSON.stringify(NOT_IN_SDK)}.filter((n) => sdk[n] !== undefined);
const tools = await root.createTools({ cwd: process.cwd() });
const read = await root.BUILTIN_TOOLS.read({ cwd: process.cwd() });
const grep = await root.BUILTIN_TOOLS.grep({ cwd: process.cwd() });
process.stdout.write(JSON.stringify({
  missing, inSdk, extra,
  tools: tools.map((x) => x.name),
  read: (await read.execute("1", { path: "greet.txt" })).content[0].text,
  grep: grep.name,
  context: (await root.discoverContextFiles()).map((f) => f.content),
  skills: (await root.discoverSkills()).skills.map((s) => s.name),
  templates: (await root.discoverPromptTemplates()).map((s) => s.name),
  slash: (await root.discoverSlashCommands()).map((s) => s.description),
  custom: (await root.discoverCustomTSCommands()).commands,
  extensions: (await root.discoverExtensions()).extensions,
  mcp: (await root.discoverMCPServers()).servers,
  system: (await root.buildSystemPrompt()).systemPrompt.join(""),
}));
`,
  );
  const got = JSON.parse(out);
  assert.deepEqual([got.missing, got.inSdk, got.extra], [[], [], []]);
  for (const name of ["read", "edit", "write", "code_grep", "glob"])
    assert.ok(got.tools.includes(name), got.tools.join(" "));
  assert.match(got.read, /hello/u);
  assert.equal(got.grep, "code_grep");
  assert.match(got.context.join(), /Tabs, not spaces/u);
  assert.ok(got.skills.includes("tidy"));
  assert.ok(got.templates.includes("greet"));
  assert.ok(got.slash.includes("Says hello"));
  assert.deepEqual([got.custom, got.extensions, got.mcp], [[], [], []]);
  assert.match(got.system, /Tabs, not spaces/u);
});

test("the examples of sdk.md run: sessions, wiring, events and closing", async (t) => {
  const l = await configured(t, [{ say: "kept" }, { say: "wired" }]);
  const out = await program(
    l,
    "sessions",
    `import { createAgentSession, discoverAuthStorage, ModelRegistry, SessionManager, AgentRegistry } from "agent-sdk";

// File-backed (default).
const { session } = await createAgentSession({ sessionManager: SessionManager.create(process.cwd()) });
const seen = new Set();
const unsubscribe = session.subscribe((event) => {
  switch (event.type) {
    case "agent_start":
    case "turn_start":
    case "tool_execution_start":
      seen.add(event.type);
      break;
    case "message_update":
      if (event.assistantMessageEvent.type === "text_delta") seen.add("text_delta");
      break;
  }
});
await session.prompt("keep me");
unsubscribe();
const file = session.sessionFile;
await session.dispose();

// In memory.
const memory = await createAgentSession({ sessionManager: SessionManager.inMemory() });
const none = memory.session.sessionFile;
await memory.session.dispose();

// Resume, open and list.
const recent = await SessionManager.continueRecent(process.cwd());
const listed = await SessionManager.list(process.cwd());
const opened = listed[0] ? await SessionManager.open(listed[0].path) : null;

// Explicit wiring.
const authStorage = await discoverAuthStorage();
const modelRegistry = new ModelRegistry(authStorage);
await modelRegistry.refresh();
const available = modelRegistry.getAvailable();
if (available.length === 0) throw new Error("No authenticated models available");
const wired = await createAgentSession({
  authStorage,
  modelRegistry,
  agentRegistry: new AgentRegistry(),
  model: available[0],
  thinkingLevel: "medium",
  sessionManager: opened,
});
await wired.session.prompt("again");
const messages = wired.session.messages.length;

// Closing.
async function closeEmbeddedSession(session, closeHostInputAndUi) {
  session.beginDispose();
  await closeHostInputAndUi();
  await session.dispose();
}
await closeEmbeddedSession(wired.session, async () => {});
process.stdout.write(JSON.stringify({ seen: [...seen], file, none: none ?? null, listed: listed.length, recent: recent.path === listed[0].path, messages }));
`,
  );
  const got = JSON.parse(out);
  assert.ok(got.seen.includes("agent_start") && got.seen.includes("text_delta"), got.seen.join());
  assert.match(got.file, /\S/u);
  assert.equal(got.none, null);
  assert.ok(got.listed >= 1 && got.recent);
  assert.ok(got.messages >= 2);
  assert.match(JSON.stringify(l.asked[1].body.messages), /keep me/u);
});

// The quick start of omp's extensions.md, as an inline factory.
test("an inline extension factory of the caller's own works as omp's example does", async (t) => {
  const l = await configured(t, [
    { calls: [["hello_extension", { name: "Ada" }]] },
    { calls: [["bash", { command: "rm -rf build" }]] },
    { say: "done" },
  ]);
  const out = await program(
    l,
    "inline",
    `import { createAgentSession, SessionManager } from "agent-sdk";

const notes = [];
let ran = 0;
function safety(pi) {
  const z = pi.zod;
  pi.setLabel("Safety + Utilities");
  pi.on("session_start", async (_event, ctx) => {
    await ctx.ui.notify(\`Extension loaded in \${ctx.cwd}\`, "info");
    notes.push("started");
  });
  pi.on("tool_call", async (event) => {
    const command = event.input.command;
    if (event.toolName === "bash" && typeof command === "string" && command.includes("rm -rf")) {
      return { block: true, reason: "Blocked by extension policy" };
    }
  });
  pi.registerTool({
    name: "hello_extension",
    label: "Hello Extension",
    description: "Return a greeting",
    parameters: z.object({ name: z.string() }),
    async execute(_toolCallId, params, _signal, _onUpdate, _ctx) {
      ran += 1;
      return { content: [{ type: "text", text: \`Hello, \${params.name}\` }], details: { greeted: params.name } };
    },
  });
  pi.registerCommand("hello-ext", {
    description: "Show queue state",
    handler: async (args, ctx) => {
      notes.push(\`command \${args} \${await ctx.hasPendingMessages?.().catch(() => "?")}\`);
    },
  });
}

const { session, extensionsResult } = await createAgentSession({
  sessionManager: SessionManager.inMemory(),
  extensions: [safety],
});
await session.prompt("greet Ada, then clean");
await session.prompt("/hello-ext now");
await new Promise((r) => setTimeout(r, 500));
process.stdout.write(JSON.stringify({ notes, ran, errors: extensionsResult.errors, active: session.getActiveToolNames() }));
await session.dispose();
`,
  );
  const got = JSON.parse(out);
  assert.equal(
    got.ran,
    1,
    JSON.stringify({
      got,
      offered: l.asked[0]?.body.tools.map((x) => x.name ?? x.function.name),
      heard: l.asked.slice(1).map((x) => x.body.messages.at(-1).content),
    }).slice(0, 1300),
  );
  assert.ok(got.notes.includes("started"), got.notes.join("; "));
  assert.ok(
    got.notes.some((n) => n.startsWith("command now")),
    got.notes.join("; "),
  );
  assert.ok(got.active.includes("hello_extension"), got.active.join(" "));
  const offered = l.asked[0].body.tools.find(
    (x) => (x.name ?? x.function.name) === "hello_extension",
  );
  assert.match(JSON.stringify(offered), /"name":\{"type":"string"\}/u);
  assert.match(JSON.stringify(l.asked[1].body.messages), /Hello, Ada/u);
  assert.match(JSON.stringify(l.asked[2].body.messages), /Blocked by extension policy/u);
  assert.equal(got.errors.length, 0);
});
