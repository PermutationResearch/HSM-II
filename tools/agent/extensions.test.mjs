// Extensions: TypeScript and JavaScript modules in omp's form, run by the chat.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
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
  assert.match(log(l), /said true blue Cy typed/);
  for (const text of ["STATUSTEXT", "WIDGETLINE", "TITLETEXT"])
    assert.ok(r.out.includes(text), r.out);
});

test("a module serves models, keeps the steps, and can stop summing up", async (t) => {
  const l = await lab(t, [
    { calls: [["todo", { items: [{ text: "one", state: "doing" }] }]] },
    { say: "done" },
  ]);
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
