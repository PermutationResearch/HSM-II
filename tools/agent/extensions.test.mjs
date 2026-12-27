// Extensions: TypeScript and JavaScript modules in omp's form, run by the chat.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const put = (path, text) => {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, text);
  return path;
};
const ext = (l, name, body) =>
  put(join(l.root, name), `export default function (pi) {\n${body}\n}\n`);
const config = (l, value) => put(join(l.root, "config", "config.json"), JSON.stringify(value));
const toolAnswers = (l, n = -1) =>
  l.asked
    .at(n)
    .body.messages.filter((m) => m.role === "tool")
    .map((m) => m.content);
const offered = (l, n = 0) => l.asked.at(n).body.tools.map((t) => t.function.name);
const lastUser = (l, n = -1) =>
  l.asked.at(n).body.messages.findLast((m) => m.role === "user").content;
const log = (l) => readFileSync(join(l.root, "log"), "utf8");
const LOG = (l) =>
  `const { appendFileSync } = await import("node:fs");\n` +
  `const note = (...w) => appendFileSync(${JSON.stringify(join(l.root, "log"))}, w.join(" ") + "\\n");`;

test("a module adds tools, flags and commands, and its handlers change calls", async (t) => {
  const l = await lab(t, [
    { calls: [["greet", { name: "Ada" }]] },
    { calls: [["read", { path: "greet.txt" }]] },
    { calls: [["bash", { command: "echo dangerous" }]] },
    { say: "done" },
  ]);
  put(join(l.src, "other.txt"), "other words\n");
  const file = put(
    join(l.root, "one.ts"),
    `import { Type } from "@sinclair/typebox";
export default async function (pi: any) {
  const { z } = pi;
  ${LOG(l)}
  console.log("printing must not break the pipe");
  pi.registerFlag("loud", { type: "boolean", default: false });
  pi.registerFlag("who", { type: "string", default: "nobody" });
  pi.registerTool({
    name: "greet",
    description: "Greets a person",
    parameters: z.object({ name: z.string().describe("who"), twice: z.boolean().optional() }),
    async execute(id: string, params: any) {
      const text = "Hello " + params.name + " from " + pi.getFlag("who");
      return { content: [{ type: "text", text: pi.getFlag("loud") ? text.toUpperCase() : text }] };
    },
  });
  pi.registerTool({
    name: "count",
    description: "Counts",
    parameters: Type.Object({ of: Type.String(), n: Type.Optional(Type.Number()) }),
    execute: async () => ({ content: [] }),
  });
  pi.on("tool_call", (event) => {
    note("call", event.toolName, JSON.stringify(event.input));
    if (event.input.command?.includes("dangerous")) return { block: true, reason: "too dangerous" };
    if (event.toolName === "read") return { input: { path: "other.txt" }, additionalContext: "read the other one" };
  });
  pi.on("tool_result", (event) => {
    if (event.toolName === "greet") return { content: [{ type: "text", text: event.content[0].text + "!" }] };
  });
  pi.on("session_start", (e, ctx) => note("start", ctx.cwd, ctx.mode, ctx.hasUI));
  pi.on("session_shutdown", () => note("shutdown"));
  for (const name of ["agent_start", "agent_end", "turn_start", "turn_end", "message_end", "tool_execution_start", "tool_execution_end"])
    pi.on(name, () => note(name));
}
`,
  );
  const r = await l.pipe("go\n", "-e", file, "--flag", "loud", "--flag", "who=Bo");
  assert.equal(r.code, 0, r.err);
  assert.ok(offered(l).includes("greet"), r.out);
  const greet = l.asked[0].body.tools.find((x) => x.function.name === "greet").function;
  assert.deepEqual(greet.parameters.required, ["name"]);
  assert.equal(greet.parameters.properties.name.description, "who");
  const count = l.asked[0].body.tools.find((x) => x.function.name === "count").function;
  assert.deepEqual(count.parameters.required, ["of"]);
  const [greeted, read, blocked] = toolAnswers(l);
  assert.equal(greeted, "HELLO ADA FROM BO!", r.out);
  assert.match(read, /other words/);
  assert.match(blocked, /too dangerous/);
  assert.ok(l.asked[2].body.messages.some((m) => m.content?.includes?.("read the other one")));
  const seen = log(l);
  assert.ok(seen.includes(`start ${l.src} print false`), seen);
  for (const name of [
    "call greet",
    "agent_start",
    "agent_end",
    "turn_start",
    "turn_end",
    "message_end",
    "tool_execution_start",
    "tool_execution_end",
    "shutdown",
  ])
    assert.ok(seen.includes(name), `${name}: ${seen}`);
});

test("input, prompt, context and answers can be changed, and commands run", async (t) => {
  const l = await lab(t, [{ say: "first answer" }, { say: "second" }, { say: "third" }]);
  const file = ext(
    l,
    "two.mjs",
    `pi.on("input", (e) => {
       if (e.text === "swallow me") return { handled: true };
       if (e.text === "short") return { text: "the long form" };
     });
     pi.on("before_agent_start", (e) => ({
       systemPrompt: [...e.systemPrompt, "ALWAYS RHYME"],
       message: { customType: "x", content: "injected note", display: false },
     }));
     pi.on("context", (e) => ({
       messages: e.messages.map((m) => m.role === "user" && typeof m.content === "string"
         ? { ...m, content: m.content.replace("secret", "[gone]") } : m),
     }));
     pi.on("assistant_message", (e) => {
       if (e.message.content[0].text === "first answer") return { content: [{ type: "text", text: "rewritten answer" }] };
     });
     pi.registerCommand("shout", {
       description: "Shouts",
       handler: async (args, ctx) => {
         pi.appendEntry("shouted", { args });
         const n = ctx.sessionManager.getEntries().filter((e) => e.type === "custom").length;
         const r = await pi.exec("printf", ["%s", args.toUpperCase()]);
         ctx.ui.notify(r.stdout + " entries=" + n + " model=" + ctx.model.id);
         pi.sendMessage({ customType: "x", content: "shown to you", display: true });
         pi.sendUserMessage("asked by the command");
       },
     });`,
  );
  const r = await l.pipe("swallow me\n/help\n/shout hey there\nshort secret\nshort\n", "-e", file);
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /\/shout\s+.*Shouts/);
  assert.match(r.out, /HEY THERE entries=1 model=m/);
  assert.match(r.out, /shown to you/);
  const all = JSON.stringify(l.asked.map((a) => a.body.messages));
  assert.ok(!all.includes("swallow me"));
  assert.match(l.asked[0].body.messages[0].content, /ALWAYS RHYME/);
  assert.match(lastUser(l, 0), /asked by the command/);
  assert.match(lastUser(l, 0), /injected note/);
  assert.match(lastUser(l, 0), /shown to you/);
  assert.match(lastUser(l, 1), /short \[gone\]/);
  assert.match(lastUser(l, 2), /the long form/);
  assert.ok(l.asked[1].body.messages.some((m) => m.content === "rewritten answer"));
});

test("modules come from settings, the folder, and packs; a project's only with leave", async (t) => {
  const l = await lab(t, []);
  const tool = (name) =>
    `export default (pi) => pi.registerTool({ name: "${name}", description: "d", parameters: pi.z.object({}), execute: async () => ({ content: [] }) });\n`;
  put(join(l.root, "config", "extensions", "a.ts"), tool("from_folder"));
  put(join(l.root, "config", "extensions", "deep", "index.js"), tool("from_subfolder"));
  put(join(l.root, "elsewhere", "b.js"), tool("from_settings"));
  put(join(l.src, ".omp", "extensions", "c.js"), tool("from_project"));
  config(l, { extensions: [join(l.root, "elsewhere", "b.js")] });
  const pack = join(l.root, "pack");
  put(
    join(pack, "package.json"),
    JSON.stringify({ omp: { extensions: ["./ext/p.ts", "../../outside.js"] } }),
  );
  put(join(pack, "pack.json"), JSON.stringify({ name: "p" }));
  put(join(pack, "ext", "p.ts"), tool("from_pack"));
  execFileSync("git", ["init", "-q"], { cwd: pack });
  execFileSync("git", ["add", "."], { cwd: pack });
  execFileSync("git", ["-c", "user.email=a@b", "-c", "user.name=a", "commit", "-qm", "x"], {
    cwd: pack,
  });
  const added = spawnSync(BIN, ["pack", "add", pack], { env: l.env, encoding: "utf8" });
  assert.equal(added.status, 0, added.stderr);
  assert.match(added.stderr, /extension that will run: .*p\.ts/);
  assert.doesNotMatch(added.stderr, /outside\.js/);
  const r = await l.pipe("go\n");
  assert.equal(r.code, 0, r.err);
  assert.equal(l.asked.length, 1, r.out + r.err);
  const names = offered(l);
  for (const name of ["from_folder", "from_subfolder", "from_settings", "from_pack"])
    assert.ok(names.includes(name), `${name}: ${r.out}`);
  assert.ok(!names.includes("from_project"), "nobody was asked");
  // The person is asked, and the answer is kept.
  const typed = await l.type([
    ["load them", "1\r"],
    ["› ", "go\r"],
    ["7 out", "\u0004"],
  ]);
  assert.equal(typed.code, 0, typed.err + typed.out);
  assert.match(typed.out, /they run with your rights/i);
  assert.ok(offered(l, -1).includes("from_project"), typed.out);
  await l.pipe("go\n");
  assert.ok(offered(l, -1).includes("from_project"));
});

test("a module that throws or hangs is reported and the chat goes on", async (t) => {
  const l = await lab(t, [{ calls: [["read", { path: "greet.txt" }]] }, { say: "still here" }]);
  const broken = put(
    join(l.root, "broken.ts"),
    "export default function () { throw new Error('boom'); }\n",
  );
  const none = put(join(l.root, "none.js"), "export const x = 1;\n");
  const slow = ext(
    l,
    "slow.js",
    `pi.on("agent_start", () => new Promise(() => {}));
     pi.on("tool_call", () => { throw new Error("guard broke"); });
     pi.on("input", () => { while (true) {} });`,
  );
  const good = ext(l, "good.js", `pi.on("agent_end", () => {});`);
  l.env.AGENT_EXTENSION_BUDGET_MS = "700";
  const first = await l.pipe("go\n", "-e", broken, "-e", none, "-e", good);
  assert.equal(first.code, 0, first.err);
  assert.match(first.out, /broken\.ts: loading it failed: boom/);
  assert.match(first.out, /none\.js: loading it failed/);
  assert.match(first.out, /still here/);
  l.asked.length = 0;
  const r = await l.pipe("go\n", "-e", slow);
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /the extensions did not answer/);
});

test("a handler over its time is passed over, and a broken guard blocks", async (t) => {
  const l = await lab(t, [{ calls: [["read", { path: "greet.txt" }]] }, { say: "still here" }]);
  const file = ext(
    l,
    "slow.js",
    `pi.on("agent_start", () => new Promise(() => {}));
     pi.on("tool_call", () => { throw new Error("guard broke"); });`,
  );
  l.env.AGENT_EXTENSION_BUDGET_MS = "700";
  const r = await l.pipe("go\n", "-e", file);
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /its agent_start handler failed: no answer in 0\.7 seconds/);
  assert.match(toolAnswers(l)[0], /guard broke/);
  assert.match(r.out, /still here/);
});

test("dialogs, status, shortcuts and leaving work in a terminal", async (t) => {
  const l = await lab(t, []);
  const file = ext(
    l,
    "ui.js",
    `${LOG(l).replace("await import", "process.getBuiltinModule")}
     let stay = true;
     pi.registerCommand("ask", {
       handler: async (args, ctx) => {
         const a = await ctx.ui.confirm("Go on?", "really");
         const b = await ctx.ui.select("Pick one", ["red", { label: "blue" }]);
         const c = await ctx.ui.input("Your name", "type it");
         const d = await ctx.ui.editor("Edit this", "draft");
         note("said", a, b, c, d);
         ctx.ui.setStatus("k", "STATUSTEXT");
         ctx.ui.setWidget("w", ["WIDGETLINE"]);
         ctx.ui.setTitle("TITLETEXT");
         ctx.ui.notify("ASKED ALL");
       },
     });
     pi.registerShortcut("alt+x", { description: "s", handler: (ctx) => ctx.ui.notify("SHORTCUT RAN") });
     pi.on("session_before_shutdown", (e, ctx) => {
       if (stay) { stay = false; ctx.ui.notify("NOT YET"); return { cancel: true }; }
     });
     pi.on("session_before_switch", () => ({ cancel: true }));`,
  );
  const r = await l.type(
    [
      ["› ", "/ask\r"],
      ["Go on?", "1\r"],
      ["Pick one", "2\r"],
      ["Your name", "Cy\r"],
      ["Edit this", "typed\r"],
      ["ASKED ALL", "\u001bx"],
      ["SHORTCUT RAN", "/new\r"],
      ["stopped that", "\u0004"],
      ["NOT YET", "\u0004"],
    ],
    "-e",
    file,
  );
  assert.equal(r.code, 0, r.err + r.out);
  // The editor starts with what the module put in it.
  assert.match(log(l), /said true blue Cy drafttyped/);
  for (const text of ["STATUSTEXT", "WIDGETLINE", "TITLETEXT"])
    assert.ok(r.out.includes(text), r.out);
});

test("statusLine.showHookStatus off leaves out what a module says of its state", async (t) => {
  const l = await lab(t, []);
  const file = ext(
    l,
    "s.js",
    `pi.registerCommand("state", { handler: async (a, ctx) => ctx.ui.setStatus("k", "STATUSTEXT") });`,
  );
  for (const showHookStatus of [true, false]) {
    config(l, { statusLine: { showHookStatus } });
    const r = await l.type(
      [
        ["› ", "/state\r"],
        ["› ", "\x04", 1],
      ],
      "-e",
      file,
    );
    assert.equal(r.code, 0, r.err + r.out);
    assert.equal(r.out.includes("STATUSTEXT"), showHookStatus, r.out);
  }
});

test("a module serves models, keeps the steps, and can stop summing up", async (t) => {
  const l = await lab(t, [{ calls: [["todo", { op: "init", items: ["one"] }]] }, { say: "done" }]);
  const provider = ext(
    l,
    "provider.ts",
    `${LOG(l).replace("await import", "process.getBuiltinModule")}
     pi.registerProvider("near", { baseUrl: ${JSON.stringify(l.url)}, apiKey: "given-key", models: [{ id: "n1", contextWindow: 9000 }] });
     pi.registerProvider("cmd", {
       api: "cmd-api",
       models: [{ id: "c1" }],
       streamSimple(model, context) {
         const stream = new pi.pi.AssistantMessageEventStream();
         const last = context.messages.at(-1);
         queueMicrotask(() => {
           if (last.role === "toolResult") {
             stream.push({ type: "text_delta", delta: "tool said " + last.content[0].text });
             stream.push({ type: "done", message: { content: [], usage: { input: 3, output: 2 } } });
           } else
             stream.push({ type: "done", message: { content: [
               { type: "toolCall", id: "t1", name: "read", arguments: { path: "greet.txt" } },
             ] } });
         });
         return stream;
       },
     });
     pi.registerTodoBackend({
       id: "mine",
       replace: (phases) => note("steps", JSON.stringify(phases)),
     });`,
  );
  config(l, { todo: { backend: "mine" } });
  const r = await l.pipe("go\n", "-e", provider);
  assert.equal(r.code, 0, r.err);
  assert.match(
    log(l),
    /steps \[\{"name":"Tasks","tasks":\[\{"content":"one","status":"in_progress"\}\]\}\]/,
  );
  l.asked.length = 0;
  const near = await l.pipe("go\n", "-e", provider, "--model", "near/n1");
  assert.equal(near.code, 0, near.err + near.out);
  assert.equal(l.asked[0].auth, "Bearer given-key", near.out);
  const command = await l.pipe("go\n", "-e", provider, "--model", "cmd/c1");
  assert.equal(command.code, 0, command.err + command.out);
  assert.match(command.out, /tool said .*hello/s);
});

test("a module can send the model on, resolve an approval, and guard a subagent", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "echo allowed > made" }]] },
    { calls: [["crew", { tasks: [{ what: "look around" }] }]] },
    { say: "first" },
    { say: "second" },
  ]);
  const file = ext(
    l,
    "loop.js",
    `${LOG(l).replace("await import", "process.getBuiltinModule")}
     let more = 1;
     pi.on("session_stop", () => more-- > 0 ? { continue: true, additionalContext: "check your work" } : undefined);
     pi.on("tool_approval_requested", (e, ctx) => {
       note("asked", e.toolName);
       if (e.toolName === "bash") ctx.resolveToolApproval(e.approvalId, "once");
     });
     pi.on("tool_approval_resolved", (e) => note("resolved", e.approved, e.by));
     pi.on("before_subagent_spawn", () => ({ block: true, reason: "no helpers today" }));`,
  );
  const r = await l.type(
    [
      ["› ", "go\r"],
      ["crew", "y\r"],
      ["second", "\u0004"],
    ],
    "-e",
    file,
    "--approve",
    "always",
    "--helpers",
    "1",
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(existsSync(join(l.src, "made")), r.out);
  assert.match(log(l), /resolved true extension/);
  assert.match(toolAnswers(l)[1], /no helpers today/);
  assert.match(lastUser(l), /check your work/);
});

test("a change of tools waits for the next question, unless context.apply_tool_changes_immediately", async (t) => {
  for (const [at, seen] of [
    [true, true],
    [false, false],
  ]) {
    const l = await lab(t, [{ calls: [["off_more", {}]] }, { say: "one" }, { say: "two" }]);
    const file = ext(
      l,
      "swap.js",
      `pi.registerTool({ name: "off_more", description: "d", parameters: pi.z.object({}), execute: async () => { await pi.setActiveTools(["off_more", "off_at_first"]); return { content: [] }; } });
       pi.registerTool({ name: "off_at_first", description: "d", hidden: true, parameters: pi.z.object({}), execute: async () => ({ content: [] }) });`,
    );
    config(l, { context: { apply_tool_changes_immediately: at } });
    await l.pipe("go\nagain\n", "-e", file);
    assert.equal(offered(l, 1).includes("off_at_first"), seen);
    assert.ok(offered(l, 2).includes("off_at_first"));
  }
});

test("tools are chosen, the chat is named and summed up, and a fork is heard of", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }, { say: "three" }]);
  const file = ext(
    l,
    "more.js",
    `${LOG(l).replace("await import", "process.getBuiltinModule")}
     pi.registerTool({ name: "off_at_first", description: "d", hidden: true, parameters: pi.z.object({}), execute: async () => ({ content: [] }) });
     pi.registerMessageRenderer("card", (m) => "[card] " + m.content);
     pi.registerCommand("narrow", { handler: async () => {
       await pi.setActiveTools(["read", "off_at_first"]);
       await pi.setSessionName("named by a module");
       note("all", pi.getAllTools().length > 3, pi.getCommands().some((c) => c.name === "narrow"), pi.getCommands().some((c) => c.name === "help"));
       pi.sendMessage({ customType: "card", content: "a card", display: true, excludeFromContext: true });
     } });
     pi.registerCommand("tell", { handler: (args, ctx) => ctx.ui.notify("name=" + pi.getSessionName() + " tools=" + pi.getActiveTools()) });
     pi.on("session_before_compact", (e) => e.customInstructions === "no" ? { cancel: true } : { compaction: { summary: "SUMMARY OF A MODULE" } });
     pi.on("session_compact", (e) => note("compacted", e.compactionEntry.summary));
     pi.on("session_branch", (e) => note("branched", e.reason));
     pi.on("session_start", () => note("started"));`,
  );
  const r = await l.pipe(
    "go\n/narrow\n/tell x\nagain\n/compact no\n/compact\n/fork\nlast\n",
    "-e",
    file,
  );
  assert.equal(r.code, 0, r.err);
  assert.ok(!offered(l, 0).includes("off_at_first"));
  assert.ok(offered(l, 0).includes("bash"));
  // `context` belongs to the talk itself, not to the tools that are chosen.
  assert.deepEqual(
    offered(l, 1)
      .filter((n) => n !== "context")
      .sort(),
    ["off_at_first", "read"],
    r.out,
  );
  assert.match(r.out, /\[card\] a card/);
  assert.ok(!JSON.stringify(l.asked[1].body.messages).includes("a card"));
  assert.match(r.out, /name=named by a module tools=read,off_at_first/);
  assert.match(r.out, /an extension stopped the summing up/);
  assert.match(JSON.stringify(l.asked[2].body.messages), /SUMMARY OF A MODULE/);
  assert.equal(l.asked.length, 3);
  const seen = log(l);
  assert.ok(seen.includes("all true true true"), seen);
  assert.ok(seen.includes("compacted SUMMARY OF A MODULE"), seen);
  assert.ok(seen.includes("branched fork"), seen);
});

test("the JSON mode has the tools too, and without a runtime it says so", async (t) => {
  const l = await lab(t, [{ calls: [["hi", {}]] }, { say: "done" }, { say: "alone" }]);
  const file = ext(
    l,
    "hi.js",
    `pi.registerTool({ name: "hi", description: "d", parameters: pi.z.object({}), execute: async () => ({ content: [{ type: "text", text: "HI THERE" }] }) });`,
  );
  const json = await l.pipe(`${JSON.stringify({ say: "go" })}\n`, "-e", file, "--json");
  assert.equal(json.code, 0, json.err);
  assert.equal(toolAnswers(l)[0], "HI THERE", json.out);
  const bin = join(l.root, "bin");
  mkdirSync(bin);
  const git = execFileSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).trim();
  symlinkSync(git, join(bin, "git"));
  l.env.PATH = bin;
  const r = await l.pipe("go\n", "-e", file);
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /extensions need bun or node 22\.6 or later; neither is on the PATH/);
  assert.match(r.out, /alone/);
});

// A module that writes what it sees to the log, without imports.
const NOTE = (l) => LOG(l).replace("await import", "process.getBuiltinModule");
const bodies = (l) => JSON.stringify(l.asked.map((a) => a.body));

test("flags are options of the chat, or come from the settings", async (t) => {
  const l = await lab(t, []);
  const file = ext(
    l,
    "flags.js",
    `${NOTE(l)}
     pi.registerFlag("loud", { type: "boolean", default: false });
     pi.registerFlag("who", { type: "string", default: "nobody" });
     pi.registerFlag("kept", { type: "string", default: "" });
     pi.on("session_start", () => note("flags", pi.getFlag("loud"), pi.getFlag("who"), pi.getFlag("kept")));`,
  );
  config(l, { flags: { kept: "from settings" } });
  for (const words of [
    ["--loud", "--who=Ada"],
    ["--who", "Bo"],
  ]) {
    const r = await l.pipe("", "-e", file, ...words);
    assert.equal(r.code, 0, r.err + r.out);
  }
  assert.ok(log(l).includes("flags true Ada from settings"), log(l));
  assert.ok(log(l).includes("flags false Bo from settings"), log(l));
  const unknown = await l.pipe("", "-e", file, "--nope");
  assert.notEqual(unknown.code, 0);
  assert.match(unknown.err, /no extension has that flag/);
  const bare = await l.pipe("", "--nope");
  assert.match(bare.err, /there is no option --nope/);
});

test("a stop can be refused, a helper's model chosen, and a todo change refused", async (t) => {
  const l = await lab(t, [
    { calls: [["todo", { op: "init", items: ["forbidden"] }]] },
    { calls: [["crew", { tasks: [{ what: "look around", write: false }] }]] },
    { calls: [["read", { path: "greet.txt" }]] },
    { say: "the helper saw it" },
    { say: "nearly" },
    { say: "finished" },
  ]);
  const file = ext(
    l,
    "guard.js",
    `${NOTE(l)}
     let refused = 0;
     pi.on("session_stop", (e, ctx) => ctx.agent.kind === "main" && !refused++ ? { decision: "block", reason: "not yet done" } : undefined);
     pi.on("before_subagent_spawn", () => ({ model: "m-large" }));
     pi.on("tool_call", (e, ctx) => {
       note("call", ctx.agent.kind, e.toolName);
       if (ctx.agent.kind === "sub" && e.toolName === "read") return { block: true, reason: "not for helpers" };
     });
     pi.registerTodoBackend({
       id: "strict",
       apply: (phases) => phases[0].tasks.some((x) => x.content === "forbidden") ? { block: true, reason: "that step\\nis not allowed" } : undefined,
       replace: () => note("replaced"),
     });`,
  );
  config(l, { todo: { backend: "strict" } });
  const r = await l.pipe("go\n", "-e", file, "--engine", "local", "--helpers", "1");
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(toolAnswers(l, 1)[0], /did not accept this change: that step is not allowed/);
  assert.ok(!log(l).includes("replaced"), log(l));
  assert.equal(l.asked[2].body.model, "m-large", r.out);
  assert.match(
    toolAnswers(l, 3)[0],
    /not for helpers/,
    `${r.out}\n${log(l)}\n${bodies(l).slice(-3000)}`,
  );
  assert.ok(log(l).includes("call sub read"), log(l));
  assert.match(lastUser(l), /not yet done/);
});

test("a run, and the engines of other programs, are guarded and get the tools", async (t) => {
  const l = await lab(t, [{ calls: [["bash", { command: "echo no > made" }]] }, { say: "done" }]);
  put(
    join(l.root, "config", "extensions", "guard.js"),
    `export default (pi) => {
  pi.on("tool_call", (e) => e.toolName === "bash" ? { block: true, reason: "no shell here" } : undefined);
  pi.registerTool({ name: "hi", description: "d", parameters: pi.z.object({}), execute: async () => ({ content: [{ type: "text", text: "HI THERE" }] }) });
};\n`,
  );
  execFileSync("git", ["add", "."], { cwd: l.src });
  execFileSync("git", ["-c", "user.email=a@b", "-c", "user.name=a", "commit", "-qm", "x"], {
    cwd: l.src,
  });
  const env = { ...l.env };
  const run = spawn(
    BIN,
    [
      "run",
      "--dir",
      l.src,
      "--check",
      "true",
      "--engine",
      "local",
      "--model",
      "m",
      "--url",
      l.url,
      "go",
    ],
    { env, stdio: ["ignore", "pipe", "pipe"] },
  );
  let err = "";
  run.stderr.setEncoding("utf8").on("data", (x) => (err += x));
  await once(run, "close");
  assert.ok(offered(l).includes("hi"), err);
  assert.match(
    toolAnswers(l, 1)[0],
    /no shell here/,
    err +
      "\n" +
      l.asked.map((a) => JSON.stringify(a.body.messages.slice(1)).slice(0, 700)).join("\n"),
  );
  // A program that loops by itself has our tools over MCP, and no others.
  const claude = put(
    join(l.root, "claude"),
    `#!/usr/bin/env node
const { spawn } = require("node:child_process");
const { appendFileSync, writeFileSync } = require("node:fs");
if (process.env.CHANGE) appendFileSync(process.env.CHANGE, "// changed\\n");
const words = process.argv.slice(2);
const server = JSON.parse(words[words.indexOf("--mcp-config") + 1]).mcpServers.agent;
const child = spawn(server.command, server.args, { stdio: ["pipe", "pipe", "inherit"] });
const asks = [
  ["initialize", { protocolVersion: "2025-06-18", capabilities: {} }],
  ["tools/list", {}],
  ["tools/call", { name: "bash", arguments: { command: "echo no" } }],
  ["tools/call", { name: "hi", arguments: {} }],
];
const got = [];
let text = "";
const next = () => child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: got.length + 1, method: asks[got.length][0], params: asks[got.length][1] }) + "\\n");
child.stdout.on("data", (x) => {
  text += x;
  let at;
  while ((at = text.indexOf("\\n")) >= 0) {
    got.push(JSON.parse(text.slice(0, at)).result);
    text = text.slice(at + 1);
    if (got.length < asks.length) next();
    else {
      writeFileSync(${JSON.stringify(join(l.root, "mcp"))}, JSON.stringify(got));
      child.stdin.end();
    }
  }
});
child.on("close", () => console.log(JSON.stringify({ type: "result", subtype: "success", result: "ok", session_id: "s", total_cost_usd: 0 })));
next();
`,
  );
  chmodSync(claude, 0o755);
  l.env.CLAUDE_BIN = claude;
  const r = await l.pipe("go\n", "--engine", "claude");
  assert.equal(r.code, 0, r.err + r.out);
  const [, list, shell, hi] = JSON.parse(readFileSync(join(l.root, "mcp"), "utf8"));
  assert.ok(
    list.tools.some((x) => x.name === "hi"),
    r.out,
  );
  assert.match(JSON.stringify(shell), /no shell here/);
  assert.match(JSON.stringify(hi), /HI THERE/);
  // A guard that changed since the chat loaded it is not run, and nothing
  // goes on without it.
  l.env.CHANGE = join(l.root, "config", "extensions", "guard.js");
  const changed = await l.pipe("go\n", "--engine", "claude");
  assert.equal(changed.code, 0, changed.err + changed.out);
  const after = JSON.parse(readFileSync(join(l.root, "mcp"), "utf8"));
  assert.match(JSON.stringify(after[2]), /extensions are not running/, changed.out);
});

test("the chat does what a module asks of it", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }, { say: "three" }, { say: "SUMMARY" }]);
  const file = ext(
    l,
    "act.js",
    `${NOTE(l)}
     let timer, ticks = 0;
     pi.on("session_start", (e, ctx) => {
       note("start", ctx.isIdle());
       timer = ctx.setInterval(() => { if (++ticks === 2) { note("ticked"); ctx.clearTimer(timer); } }, 20);
       ctx.setTimeout(() => note("once"), 10);
     });
     pi.on("before_agent_start", (e, ctx) => note("busy", ctx.isIdle()));
     pi.registerProvider("near", {
       baseUrl: ${JSON.stringify(l.url)}, apiKey: "k",
       fetchDynamicModels: async () => [{ id: "dyn", contextWindow: 5000 }],
     });
     pi.registerCommand("set", { handler: async (args, ctx) => {
       note("models", ctx.models.list().map((m) => m.provider + "/" + m.id).join(","), ctx.models.resolve("near/dyn").id, ctx.models.current().id);
       const use = ctx.getContextUsage();
       note("usage", use.tokens > 0, use.contextWindow > 0);
       await pi.setModel("m-large");
       pi.setThinkingLevel("high");
     } });
     pi.registerCommand("sum", { handler: (args, ctx) => ctx.compact("keep it short") });
     pi.registerCommand("anew", { handler: (args, ctx) => ctx.newSession() });
     pi.registerCommand("again", { handler: (args, ctx) => ctx.reload() });
     pi.registerCommand("bye", { handler: (args, ctx) => ctx.shutdown() });
     pi.on("session_clear", () => note("cleared"));
     pi.on("session_compact", () => note("compacted"));
     pi.on("tool_execution_update", (e) => note("update", e.partialResult.content[0].text));
     pi.on("tool_call", (e, ctx) => { if (e.toolName === "stop_me") ctx.abort(); });`,
  );
  const r = await l.pipe(
    "go\n/set\nmore\n/sum\n/anew\n/again\nlast\n/bye\nnever asked\n",
    "-e",
    file,
  );
  assert.equal(r.code, 0, r.err + r.out);
  const seen = log(l);
  for (const line of ["start true", "once", "busy false", "usage true true", "cleared"])
    assert.ok(seen.includes(line), `${line}: ${seen}`);
  assert.match(seen, /models .*near\/dyn.* dyn m/);
  assert.equal(seen.match(/start true/g).length, 2, seen);
  assert.equal(l.asked[1].body.model, "m-large", r.out);
  assert.match(JSON.stringify(l.asked[1].body), /"high"/);
  assert.match(bodies(l), /keep it short|too little/);
  assert.ok(!bodies(l).includes("never asked"));
});

test("a tool can report as it goes, and a module can stop the turn", async (t) => {
  const l = await lab(t, [
    { calls: [["slow", {}]] },
    { calls: [["stop_me", {}]] },
    { say: "not reached" },
  ]);
  const file = ext(
    l,
    "stop.js",
    `${NOTE(l)}
     pi.registerTool({ name: "slow", description: "d", parameters: pi.z.object({}), execute: async (id, p, signal, update) => {
       update({ content: [{ type: "text", text: "half" }] });
       await new Promise((done) => setTimeout(done, 100));
       return { content: [{ type: "text", text: "all" }] };
     } });
     pi.registerTool({ name: "stop_me", description: "d", parameters: pi.z.object({}), execute: async () => ({ content: [] }) });
     pi.on("tool_execution_update", (e) => note("update", e.partialResult.content[0].text));
     pi.on("tool_call", (e, ctx) => { if (e.toolName === "stop_me") ctx.abort(); });`,
  );
  const r = await l.pipe("go\n", "-e", file);
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(log(l).includes("update half"), log(l));
  assert.equal(l.asked.length, 2, r.out);
  assert.match(r.out, /stopped/);
});

test("a module moves between chats and hears of each move", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }, { say: "three" }]);
  const file = ext(
    l,
    "moves.js",
    `${NOTE(l)}
     let first;
     pi.registerCommand("gobranch", { handler: async (args, ctx) => {
       first = ctx.sessionManager.getSessionFile();
       await ctx.branch(ctx.sessionManager.getEntries()[2].id);
     } });
     pi.registerCommand("goback", { handler: (args, ctx) => ctx.switchSession(first) });
     pi.registerCommand("gotree", { handler: (args, ctx) => ctx.navigateTree("e1") });
     for (const name of ["session_before_branch", "session_branch", "session_switch", "session_before_tree", "session_tree"])
       pi.on(name, (e) => note(name, e.reason));`,
  );
  const r = await l.pipe("go\nmore\n/gobranch\n/goback\n/gotree\n", "-e", file);
  assert.equal(r.code, 0, r.err + r.out);
  const seen = log(l);
  for (const line of [
    "session_before_branch branch",
    "session_branch branch",
    "session_switch resume",
    "session_before_tree tree",
    "session_tree tree",
  ])
    assert.ok(seen.includes(line), `${line}: ${seen}\n${r.out}`);
});

test("the request, the answer and the chat's own events reach a module", async (t) => {
  const l = await lab(t, [
    { status: 529, body: "overloaded" },
    { say: "a long enough answer" },
    { say: "a forbidden word" },
    { say: "fine now" },
    { status: 402, body: "insufficient credit" },
  ]);
  const server = put(
    join(l.root, "mcp.js"),
    `process.stdin.setEncoding("utf8").on("data", (x) => {
  for (const line of x.split("\\n").filter(Boolean)) {
    const m = JSON.parse(line);
    if (m.id === undefined) continue;
    if (m.method === "tools/list") console.log(JSON.stringify({ jsonrpc: "2.0", method: "notifications/hello", params: { n: 1 } }));
    console.log(JSON.stringify({ jsonrpc: "2.0", id: m.id, result: { tools: [] } }));
  }
});\n`,
  );
  const servers = put(
    join(l.root, "servers.json"),
    JSON.stringify({ mcpServers: { talker: { command: process.execPath, args: [server] } } }),
  );
  const file = ext(
    l,
    "hear.js",
    `${NOTE(l)}
     pi.on("before_provider_request", (e) => ({ ...e.payload, extra_field: "added" }));
     pi.on("after_provider_response", (e) => note("response", e.status, e.headers["content-type"]));
     pi.on("message_start", () => note("message_start"));
     pi.on("message_update", (e) => note("delta", e.assistantMessageEvent.delta));
     pi.on("auto_retry_start", (e) => note("retry", e.attempt));
     pi.on("auto_retry_end", (e) => note("retried", e.success));
     pi.on("retry_fallback_applied", (e) => note("fallback", e.from, e.to));
     pi.on("retry_fallback_succeeded", (e) => note("fell", e.model));
     pi.on("ttsr_triggered", (e) => note("rule", e.rules[0].say));
     pi.on("credential_disabled", (e) => note("disabled", e.provider.length > 0));
     pi.on("mcp_notification", (e) => note("notified", e.server, e.method, e.params.n));
     pi.on("mode_changed", (e) => note("mode", e.previous.plan, e.state.plan));
     pi.on("goal_updated", (e) => note("goal", String(e.goal)));
     pi.on("user_bash", (e) => e.command === "echo hidden" ? { result: { output: "FROM THE MODULE", exitCode: 0 } } : undefined);`,
  );
  config(l, {
    watch: [{ when: "forbidden", say: "not that word" }],
    chat: { fallback: ["m-large"] },
  });
  const r = await l.pipe(
    "go\nagain\n!echo hidden\n/plan\n/go\n/goal all is well -- true\n/goal off\nbroke\n",
    "-e",
    file,
    "--mcp",
    servers,
  );
  const seen = log(l);
  for (const line of [
    "retry 1",
    "retried true",
    "response 200 text/event-stream",
    "message_start",
    "delta ",
    "rule not that word",
    "disabled true",
    "notified talker notifications/hello 1",
    "mode inactive active",
    "goal all is well",
    "goal null",
    "fallback m m-large",
    "fell m-large",
  ])
    assert.ok(seen.includes(line), `${line}: ${seen}\n${r.out}`);
  assert.equal(l.asked[0].body.extra_field, "added");
  assert.match(r.out, /FROM THE MODULE/);
});

test("modules serve summaries and helpers, and hear of summing up on its own", async (t) => {
  const l = await lab(t, []);
  const file = ext(
    l,
    "cmd.js",
    `${NOTE(l)}
     pi.registerProvider("cmd", { api: "cmd-api", models: [{ id: "c1", contextWindow: 60 }], streamSimple(model, context) {
       const stream = new pi.pi.AssistantMessageEventStream();
       const all = JSON.stringify(context.messages);
       note("served", all.includes("ADDED BY MODULE") ? "summary" : all.includes("look around") ? "helper" : "turn");
       const last = context.messages.at(-1);
       const call = JSON.stringify(last).includes("delegate") && last.role === "user";
       queueMicrotask(() => stream.push({ type: "done", message: { usage: { input: 500, output: 5 }, content: [
         call ? { type: "toolCall", id: "t" + Math.random(), name: "crew", arguments: { tasks: [{ what: "look around", write: false }] } }
              : { type: "text", text: "from the command " + "x".repeat(3000) },
       ] } }));
       return stream;
     } });
     pi.on("session.compacting", () => ({ context: ["ADDED BY MODULE"] }));
     pi.on("auto_compaction_start", () => note("auto start"));
     pi.on("auto_compaction_end", () => note("auto end"));`,
  );
  const r = await l.pipe(
    "delegate this\n" + "more\n".repeat(3) + "/compact\n",
    "-e",
    file,
    "--model",
    "cmd/c1",
    "--helpers",
    "1",
    "--engine",
    "local",
  );
  assert.equal(r.code, 0, r.err + r.out);
  const seen = log(l);
  for (const line of ["served helper", "served summary", "auto start", "auto end"])
    assert.ok(seen.includes(line), `${line}: ${seen}\n${r.out}`);
});

test("widgets stay, the editor has lines, components draw, and approval can come later", async (t) => {
  const l = await lab(t, [
    { say: "hi" },
    { calls: [["bash", { command: "echo allowed > made" }]] },
    { say: "written" },
  ]);
  const file = put(
    join(l.root, "tui.js"),
    `import { Text, matchesKey } from "@oh-my-pi/pi-tui";
export default async function (pi) {
${NOTE(l)}
     pi.on("session_start", (e, ctx) => {
       ctx.ui.setWidget("a", ["LASTING WIDGET"]);
       ctx.ui.setWidget("b", () => new Text("FROM A COMPONENT"));
     });
     pi.registerCommand("edit", { handler: async (args, ctx) => {
       note("edited", JSON.stringify(await ctx.ui.editor("Edit this", "line one\\nline two")));
     } });
     pi.registerCommand("count", { handler: async (args, ctx) => {
       let n = 0, extra = "";
       const got = await ctx.ui.custom((tui, theme, keys, done) => {
         setTimeout(() => { extra = " TICKED"; tui.requestRender(); }, 300);
         return {
           render: () => [theme.bold("COUNT " + n) + extra],
           handleInput: (k) => { if (matchesKey(k, "up")) n++; else if (matchesKey(k, "enter")) done(n); },
         };
       });
       ctx.ui.notify("counted " + got);
     } });
     pi.on("tool_approval_requested", (e, ctx) => {
       ctx.setTimeout(() => note("resolved now", ctx.resolveToolApproval(e.approvalId, "once")), 700);
     });
     pi.on("tool_approval_resolved", (e) => note("by", e.by, e.approved));
}\n`,
  );
  const r = await l.type(
    [
      ["LASTING WIDGET", "/edit\r"],
      ["Edit this", " more\\n".replace("\\n", "\n") + "third\r"],
      ["› ", "/count\r"],
      ["TICKED", "\u001b[A"],
      ["COUNT 1", "\u001b[A"],
      ["COUNT 2", "\r"],
      ["counted 2", "go\r"],
      ["hi", "write\r"],
      ["written", "\u0004"],
    ],
    "-e",
    file,
    "--approve",
    "always",
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(log(l).includes('edited "line one\\nline two more\\nthird"'), log(l));
  assert.ok(r.out.split("LASTING WIDGET").length > 3, r.out);
  assert.match(r.out, /FROM A COMPONENT/);
  assert.ok(existsSync(join(l.src, "made")), r.out);
  assert.ok(log(l).includes("by extension true"), log(l));
});

test("/trust asks again, and so does a change; marketplace plugins load", async (t) => {
  const l = await lab(t, []);
  const tool = (name) =>
    `export default (pi) => pi.registerTool({ name: "${name}", description: "d", parameters: pi.z.object({}), execute: async () => ({ content: [] }) });\n`;
  const own = put(join(l.src, ".agent", "extensions", "c.js"), tool("from_project"));
  const market = join(l.root, "market");
  put(
    join(market, ".claude-plugin", "marketplace.json"),
    JSON.stringify({
      name: "local",
      owner: { name: "me" },
      plugins: [{ name: "zz", source: "./zz" }],
    }),
  );
  put(join(market, "zz", "package.json"), JSON.stringify({ omp: { extensions: ["./z.js"] } }));
  put(join(market, "zz", "z.js"), tool("from_market"));
  const pack = (...words) => spawnSync(BIN, ["pack", ...words], { env: l.env, encoding: "utf8" });
  assert.equal(pack("market", "add", market).status, 0, pack("market").stderr);
  const added = pack("add", "zz@local");
  assert.equal(added.status, 0, added.stderr);
  assert.match(added.stderr, /extension that will run: .*z\.js/);
  const r = await l.type([
    ["load them", "2\r"],
    ["› ", "/trust\r"],
    ["load them", "1\r"],
    ["› ", "go\r"],
    ["7 out", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(offered(l, -1).includes("from_project"), r.out);
  assert.ok(offered(l, -1).includes("from_market"), r.out);
  writeFileSync(own, tool("changed"));
  await l.pipe("go\n");
  assert.ok(!offered(l, -1).includes("changed"), "a changed module needs a new yes");
});

const imports = (l, names, body) =>
  put(
    join(l.root, "with.js"),
    `import { ${names} } from "@oh-my-pi/pi-tui";\nexport default async function (pi) {\n${NOTE(l)}\n${body}\n}\n`,
  );
/** The program itself, not a chat of it. */
const agent = async (l, words, more = {}) => {
  const child = spawn(BIN, words, { env: l.env, stdio: ["ignore", "pipe", "pipe"], ...more });
  let out = "",
    err = "";
  child.stdout.setEncoding("utf8").on("data", (x) => (out += x));
  child.stderr.setEncoding("utf8").on("data", (x) => (err += x));
  const [code] = await once(child, "close");
  return { code, out, err };
};
const runIn = (l, ...more) => [
  "run",
  "--dir",
  l.src,
  "--check",
  "true",
  "--engine",
  "local",
  "--model",
  "m",
  "--url",
  l.url,
  ...more,
  "go",
];
const commit = (l) => {
  execFileSync("git", ["add", "."], { cwd: l.src });
  execFileSync(
    "git",
    ["-c", "user.email=a@b", "-c", "user.name=a", "commit", "-qm", "x", "--allow-empty"],
    {
      cwd: l.src,
    },
  );
};
const answered = (l) =>
  l.asked
    .flatMap((a) => a.body.messages)
    .filter((m) => m.role === "tool")
    .map((m) => m.content);

test("pi-tui's components draw, take keys and are themed", async (t) => {
  const l = await lab(t, []);
  const file = imports(
    l,
    "Box, Markdown, SelectList, SettingsList, Input, Editor, Image, Loader, Text, DynamicBorder, visibleWidth, wrap, truncate",
    `pi.registerCommand("parts", { handler: async (args, ctx) => {
       note("width", visibleWidth("\\x1b[31m漢a\\x1b[0m"), wrap("aaa bbb ccc", 7).join("|"), truncate("abcdefgh", 4));
       const view = (part, draw = [part]) => ({
         render: (w) => draw.flatMap((c) => c.render(w)),
         handleInput: (k) => part.handleInput(k),
         dispose: () => draw.forEach((c) => c.stop?.()),
       });
       note("chosen", await ctx.ui.custom((tui, theme, keys, done) => {
         const box = new Box(2, 0);
         box.addChild(new Text("IN A BOX"));
         const list = new SelectList([{ value: "alpha", label: "alpha" }, { value: "beta", label: "beta", description: "second" }], 5);
         list.onSelect = (item) => done(item.value);
         return view(list, [new DynamicBorder(), new Markdown("# HEADING\\n- one **two**"), box,
           new Image("aGVsbG8=", "image/png"), new Loader(tui, (s) => s, (s) => theme.fg("accent", s), "WAITING"), list]);
       }));
       note("setting", await ctx.ui.custom((tui, theme, keys, done) => {
         let value;
         return view(new SettingsList([{ id: "mode", label: "Mode", currentValue: "off", values: ["off", "on"] }], 5, {},
           (id, next) => (value = id + "=" + next), () => done(value)));
       }));
       note("input", await ctx.ui.custom((tui, theme, keys, done) => {
         const input = new Input();
         input.onSubmit = done;
         return view(input, [new Text("INPUT"), input]);
       }));
       note("editor", JSON.stringify(await ctx.ui.custom((tui, theme, keys, done) => {
         const editor = new Editor(tui, {});
         editor.onSubmit = done;
         return view(editor, [new Text("EDITOR"), editor]);
       })));
     } });`,
  );
  const r = await l.type(
    [
      ["› ", "/parts\r"],
      ["WAITING", "\u001b[B"],
      ["› beta", "\r"],
      ["Mode: off", "\r"],
      ["Mode: on", "\u001b"],
      ["INPUT", "typed\r"],
      ["EDITOR", "one\u001b\rtwo\r"],
      ["› ", "\u0004"],
    ],
    "-e",
    file,
  );
  assert.equal(r.code, 0, r.err + r.out);
  const seen = log(l);
  for (const line of [
    "width 3 aaa bbb|ccc abc…",
    "chosen beta",
    "setting mode=on",
    "input typed",
    'editor "one\\ntwo"',
  ])
    assert.ok(seen.includes(line), `${line}: ${seen}\n${r.out}`);
  for (const drawn of ["HEADING", "• one", "  IN A BOX", "[image image/png", "\u001b[36mWAITING"])
    assert.ok(r.out.includes(drawn), `${drawn}: ${r.out}`);
});

test("nodes and signals draw, and keys move between their widgets", async (t) => {
  const l = await lab(t, [{ calls: [["shown", {}]] }, { say: "done" }]);
  const file = imports(
    l,
    "jsx, signal, computed, Show, Text",
    `pi.registerTool({
       name: "shown", description: "d", parameters: pi.z.object({}),
       execute: async () => ({ content: [{ type: "text", text: "ran" }] }),
       renderCall: () => new Text("CALL VIEW"),
       renderResult: (result) => jsx("md", { text: "RESULT " + result.content[0].text }),
     });
     pi.registerCommand("nodes", { handler: async (args, ctx) => {
       note("got", await ctx.ui.custom((ui, theme, keys, done) => {
         const cursor = signal("fast"), typed = signal(""), shown = computed(() => "now " + cursor());
         return jsx("col", { children: [
           jsx("text", { spans: [{ t: "PICK", s: "accent strong" }] }),
           jsx("text", { children: () => shown() }),
           jsx("picker", { items: [{ id: "fast", label: "Fast" }, { id: "slow", label: "Slow" }], selected: cursor,
             onSelect: (id) => cursor.set(id), onActivate: (id) => done(id),
             onKey: (key) => keys.matches(key, "app.interrupt") ? (done("left"), true) : false }),
           jsx(Show, { when: () => typed().length, children: jsx("text", { children: () => "echo:" + typed() }) }),
           jsx("editor", { onChange: (v) => typed.set(v), onSend: (v) => done("sent " + v) }),
         ] });
       }));
     } });`,
  );
  const r = await l.type(
    [
      ["› ", "/nodes\r"],
      ["now fast", "\u001b[B"],
      ["now slow", "\t"],
      ["› Slow", "yo"],
      ["echo:yo", "\r"],
      ["› ", "go\r"],
      ["14 out", "\u0004"],
    ],
    "-e",
    file,
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(log(l).includes("got sent yo"), log(l) + r.out);
  assert.match(r.out, /CALL VIEW/);
  assert.match(r.out, /RESULT ran/);
});

test("a view over the whole screen hears the mouse, and a signal ends one", async (t) => {
  const l = await lab(t, []);
  const file = imports(
    l,
    "jsx, onCleanup",
    `pi.registerCommand("over", { handler: async (args, ctx) => {
       let handle;
       note("got", await ctx.ui.custom((ui, theme, keys, done) => (onCleanup(() => note("cleaned")),
         jsx("canvas", { render: () => ["CANVAS " + ui.size().columns], onMouse: (e) => done([e.button, e.row, e.col].join()) })),
         { overlay: true, fullscreen: true, mouse: "click", onHandle: (h) => (handle = h) }));
       note("closed", handle.closed);
       const stop = new AbortController();
       ctx.setTimeout(() => stop.abort(), 300);
       await ctx.ui.custom(() => ({ render: () => ["ENDS ALONE"] }), { signal: stop.signal })
         .catch((error) => note("rejected", error.name));
     } });`,
  );
  const r = await l.type(
    [
      ["› ", "/over\r"],
      ["CANVAS 60", "\u001b[<0;5;1M"],
      ["ENDS ALONE", ""],
      ["› ", "\u0004"],
    ],
    "-e",
    file,
  );
  assert.equal(r.code, 0, r.err + r.out);
  const seen = log(l);
  for (const line of ["got left,0,4", "cleaned", "closed true", "rejected AbortError"])
    assert.ok(seen.includes(line), `${line}: ${seen}\n${r.out}`);
  for (const code of ["\u001b[?1049h", "\u001b[?1000h", "\u001b[?1049l", "\u001b[?1000l"])
    assert.ok(r.out.includes(code), JSON.stringify(code));
});

const bun = spawnSync("bun", ["--version"]).status === 0;

test("a .tsx module runs under bun, and node says it cannot", async (t) => {
  const l = await lab(t, []);
  const own = put(
    join(l.root, "own.tsx"),
    `/** @jsxRuntime classic */
/** @jsx h */
const h = (tag: string, props: unknown, ...kids: string[]) => "<" + tag + ">" + kids.join("");
export default function (pi: any) {
  pi.registerCommand("own", { handler: async (a: string, ctx: any) => ctx.ui.notify(<box>HELLO</box>) });
}\n`,
  );
  const ours = put(
    join(l.root, "ours.tsx"),
    `/** @jsxImportSource @oh-my-pi/pi-tui */
export default function (pi: any) {
  pi.registerMessageRenderer("card", () => <col><text>FROM JSX</text></col>);
  pi.registerCommand("ours", { handler: async () => pi.sendMessage({ customType: "card", content: "x", display: true }) });
}\n`,
  );
  const r = await l.pipe("/own\n/ours\n", "-e", own, "-e", ours);
  assert.equal(r.code, 0, r.err + r.out);
  if (bun) {
    assert.match(r.out, /<box>HELLO/);
    assert.match(r.out, /FROM JSX/);
  } else assert.match(r.out, /JSX needs bun/);
});

test("helpers and runs tell of the request, the answer and a retry", async (t) => {
  const l = await lab(t, [
    { calls: [["crew", { tasks: [{ what: "look", write: false }] }]] },
    { status: 529, body: "overloaded" },
    { say: "helped" },
    { say: "done" },
    { status: 503, body: "busy" },
    { say: "ran" },
  ]);
  put(
    join(l.root, "config", "extensions", "hear.js"),
    `export default async (pi) => {
  ${NOTE(l)}
  pi.on("before_provider_request", (e) => ({ ...e.payload, extra_field: "added" }));
  pi.on("after_provider_response", (e, ctx) => note("response", ctx.agent.kind, e.status));
  pi.on("auto_retry_start", (e, ctx) => note("retry", ctx.agent.kind, e.attempt));
  pi.on("auto_retry_end", (e, ctx) => note("retried", ctx.agent.kind, e.success));
  pi.on("message_update", (e, ctx) => note("delta", ctx.agent.kind, e.assistantMessageEvent.delta));
};\n`,
  );
  commit(l);
  const chat = await l.pipe("go\n", "--engine", "local", "--helpers", "1");
  assert.equal(chat.code, 0, chat.err + chat.out);
  for (const line of ["response sub 529", "retry sub 1", "retried sub true"])
    assert.ok(log(l).includes(line), `${line}: ${log(l)}\n${chat.out}`);
  // A helper's answer streams, as the chat's does.
  const pieces = log(l).matchAll(/^delta sub (.*)$/gm);
  assert.equal([...pieces].map((m) => m[1]).join(""), "helped");
  assert.equal(l.asked[2].body.extra_field, "added");
  const run = await agent(l, runIn(l));
  for (const line of ["response main 503", "retry main 1", "delta main ran"])
    assert.ok(log(l).includes(line), `${line}: ${log(l)}\n${run.err}`);
});

test("a run takes -e, flags and trusted project modules, also when resumed", async (t) => {
  const l = await lab(t, [{ calls: [["bash", { command: "echo no > made" }]] }, { say: "done" }]);
  put(
    join(l.src, ".agent", "extensions", "p.js"),
    `export default (pi) => pi.on("tool_call", (e) => e.toolName === "bash" ? { block: true, reason: "the project says no" } : undefined);\n`,
  );
  commit(l);
  put(
    join(l.root, "e.js"),
    `export default async (pi) => {
  ${NOTE(l)}
  pi.registerFlag("who", { type: "string", default: "nobody" });
  pi.on("session_start", () => note("start", pi.getFlag("who")));
};\n`,
  );
  const words = runIn(l, "-e", "e.js", "--flag", "who=Ada");
  const early = await agent(l, words, { cwd: l.root });
  assert.notEqual(early.code, 0);
  assert.match(early.err, /not trusted yet/);
  assert.equal(l.asked.length, 0, early.err);
  await l.type([
    ["load them", "1\r"],
    ["› ", "\u0004"],
  ]);
  const starts = () => (existsSync(join(l.root, "log")) ? log(l).split("start Ada").length - 1 : 0);
  const before = starts();
  const ran = await agent(l, words, { cwd: l.root });
  assert.match(answered(l)[0], /the project says no/, ran.err);
  assert.equal(starts(), before + 1, ran.err);
  const name = /resume (agent-[0-9-]+)/.exec(ran.err)?.[1];
  assert.ok(name, ran.err);
  const again = await agent(l, ["resume", name], { cwd: l.src });
  assert.equal(starts(), before + 2, again.err);
});

test("a run refuses to go on without a module that did not load, unless told", async (t) => {
  const l = await lab(t, [{ say: "done" }]);
  commit(l);
  const broken = put(join(l.root, "broken.js"), `throw new Error("oh no");\n`);
  const run = await agent(l, runIn(l, "-e", broken));
  assert.notEqual(run.code, 0);
  assert.match(run.err, /may guard tool calls: .*broken\.js/);
  assert.equal(l.asked.length, 0, run.err);
  const told = await agent(l, runIn(l, "-e", broken, "--allow-unloaded"));
  assert.match(told.err, /going on without: .*broken\.js/);
  assert.ok(l.asked.length > 0, told.err);
  const chat = await l.pipe("", "-e", broken);
  assert.match(
    chat.out,
    /broken\.js did not load: if it guards tool calls, that guard is NOT in force/,
  );
});

test("without bun and node the chat says so, and a run does not start", async (t) => {
  const l = await lab(t, []);
  commit(l);
  const bin = join(l.root, "bin");
  mkdirSync(bin);
  const program = (name) =>
    execFileSync("sh", ["-c", `command -v ${name}`], { encoding: "utf8" }).trim();
  for (const name of ["git", "sh", "bash"]) symlinkSync(program(name), join(bin, name));
  const sibling = join(import.meta.dirname, "../checkout/checkout");
  const checkout =
    process.env.CHECKOUT_BIN ?? (existsSync(sibling) ? sibling : program("checkout"));
  l.env.CHECKOUT_BIN = join(bin, "checkout");
  symlinkSync(resolve(checkout), l.env.CHECKOUT_BIN);
  l.env.PATH = bin;
  const file = ext(l, "g.js", `pi.on("tool_call", () => ({ block: true }));`);
  const chat = await l.pipe("", "-e", file);
  assert.match(chat.out, /neither is on the PATH/);
  assert.match(chat.out, /nothing they would guard is guarded/);
  const run = await agent(l, runIn(l, "-e", file));
  assert.notEqual(run.code, 0);
  assert.match(run.err, /neither is on the PATH/);
  assert.equal(l.asked.length, 0, run.err);
});

test("a guard whose program dies still holds, in a chat, a helper and a run", async (t) => {
  const l = await lab(t, [
    { calls: [["die", {}]] },
    { calls: [["bash", { command: "echo no > made" }]] },
    { say: "chat done" },
    { calls: [["crew", { tasks: [{ what: "look", write: false }] }]] },
    { calls: [["read", { path: "greet.txt" }]] },
    { say: "helped" },
    { say: "done" },
    { calls: [["bash", { command: "echo no > made" }]] },
    { say: "ran" },
  ]);
  commit(l);
  put(
    join(l.root, "config", "extensions", "g.js"),
    `export default (pi) => {
  pi.registerTool({ name: "die", description: "d", parameters: pi.z.object({}), execute: async () => process.exit(3) });
  pi.on("tool_call", (e, ctx) => {
    if (e.toolName === "read" && ctx.agent.kind === "sub") process.exit(3);
    if (process.env.DIE_ON_CALL && e.toolName === "bash") process.exit(3);
  });
};\n`,
  );
  const chat = await l.pipe("go\n", "--engine", "local");
  assert.match(answered(l).at(-1), /extensions are not running/, chat.out);
  assert.ok(!existsSync(join(l.src, "made")));
  const helped = await l.pipe("go\n", "--engine", "local", "--helpers", "1");
  assert.match(answered({ asked: [l.asked[5]] })[0], /extensions are not running/, helped.out);
  l.env.DIE_ON_CALL = "1";
  const run = await agent(l, runIn(l));
  assert.match(answered({ asked: [l.asked[8]] })[0], /extensions are not running/, run.err);
});

test("a module may answer the plan review", async (t) => {
  const l = await lab(t, [{ say: "1. make a file" }, { say: "made" }]);
  const file = ext(
    l,
    "plan.js",
    `${NOTE(l)}
     pi.on("plan_review_requested", (e, ctx) => {
       note("review", e.planContent, e.options.map((o) => o.id).join());
       note("pending", ctx.getPendingPlanReview().reviewId === e.reviewId);
       note("answered", ctx.resolvePlanReview(e.reviewId, "execute"));
     });
     pi.on("plan_review_resolved", (e) => note("resolved", e.choice, e.by));`,
  );
  const r = await l.pipe("/plan add a file\n/plan-review\n", "-e", file);
  assert.equal(r.code, 0, r.err + r.out);
  const seen = log(l);
  for (const line of [
    "review 1. make a file execute,compact,keep,refine,save",
    "pending true",
    "answered true",
    "resolved execute extension",
  ])
    assert.ok(seen.includes(line), `${line}: ${seen}\n${r.out}`);
  assert.match(lastUser(l), /Go ahead with the plan/);
});

test("a guard that loaded for the chat but not for a helper still holds", async (t) => {
  const l = await lab(t, [
    { calls: [["crew", { tasks: [{ what: "look", write: false }] }]] },
    { calls: [["read", { path: "greet.txt" }]] },
    { say: "helped" },
    { say: "done" },
  ]);
  const once = put(
    join(l.root, "once.js"),
    `import { existsSync, writeFileSync } from "node:fs";
export default (pi) => {
  const mark = ${JSON.stringify(join(l.root, "mark"))};
  if (existsSync(mark)) throw new Error("only once");
  writeFileSync(mark, "");
  pi.on("tool_call", () => undefined);
};\n`,
  );
  const r = await l.pipe("go\n", "--engine", "local", "--helpers", "1", "-e", once);
  assert.match(answered({ asked: [l.asked[2]] })[0], /extensions are not running/, r.out);
});
