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
