// What modules put on the screen, and into the line one types in.
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./chat-bench.mjs";

const module = (l, body) => {
  const path = join(l.root, "views.mjs");
  writeFileSync(
    path,
    `import { appendFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { createContext, useContext, jsx, Image } from "@oh-my-pi/pi-tui";
const note = (x) => appendFileSync(${JSON.stringify(join(l.root, "log"))}, JSON.stringify(x) + "\\n");
export default (pi) => {
${body}
};
`,
  );
  return path;
};
const seen = (l) =>
  existsSync(join(l.root, "log")) ? readFileSync(join(l.root, "log"), "utf8") : "";

test("a module hooks into the line one types in", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  const file = module(
    l,
    `pi.on("session_start", (e, ctx) => {
  const composer = ctx.ui.composer;
  composer.addKeyHandler((key) => {
    if (key.id !== "ctrl+t") return false;
    note({ had: ctx.ui.getEditorText() });
    ctx.ui.setEditorText("see #tag");
    return true;
  });
  composer.addDecorator((text) => [...text.matchAll(/#\\w+/g)].map((m) => ({ from: m.index, to: m.index + m[0].length, s: "accent" })));
  composer.setSubmitTransform((text) => (text === "no" ? undefined : text.startsWith("/") ? text : text + " please"));
  ctx.ui.onTerminalInput((data) => (data === "q" ? { data: "Q" } : undefined));
});
pi.registerCommand("fill", { handler: async (args, ctx) => ctx.ui.setEditorText("filled by a command") });`,
  );
  const r = await l.type(
    [
      ["› ", "no\r"],
      ["no", "\x15"],
      ["› ", "ab\x14"],
      ["#tag", " q\r"],
      ["ok", "/fill\r"],
      ["filled by a command", "\x15\x04"],
    ],
    "-e",
    file,
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(seen(l), /\{"had":"ab"\}/);
  assert.match(r.out, /\x1b\[36m#tag\x1b\[0m/);
  assert.equal(l.asked.length, 1);
  assert.equal(l.asked[0].body.messages.at(-1).content, "see #tag Q please");
});

test("views: an overlay over the talk, contexts, pictures, paste, the light theme", async (t) => {
  const l = await lab(t, [{ say: "earlier words of the model" }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ chat: { theme: "light" } }),
  );
  const png =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
  const file = module(
    l,
    `const Who = createContext("nobody");
const Name = () => jsx("text", { spans: [{ t: "for " + useContext(Who), s: "accent" }] });
pi.registerCommand("show", { handler: async (args, ctx) => {
  note({ got: await ctx.ui.custom((ui, theme, keys, done) => jsx("col", { children: [
    jsx(Who.Provider, { value: "ada", children: jsx(Name, {}) }),
    jsx(Name, {}),
    new Image("${png}", "image/png", undefined, { maxWidthCells: 4 }),
    jsx("editor", { onPaste: (text) => note({ pasted: text }), onSend: (v) => done(v) }),
  ] }), { overlay: true }), theme: ctx.ui.theme.name });
} });`,
  );
  const r = await l.type(
    [
      ["› ", "hello\r"],
      ["earlier words", ""],
      ["› ", "/show\r"],
      ["for nobody", "\x1b[200~two\nlines\x1b[201~"],
      ["for nobody", "\r"],
      ["› ", "\x04"],
    ],
    "-e",
    file,
    { TERM_PROGRAM: "iTerm.app" },
  );
  assert.equal(r.code, 0, r.err + r.out);
  const over = r.out.slice(r.out.indexOf("\x1b[?1049h"));
  assert.match(over, /earlier words of the model/);
  assert.match(over, /\x1b\[38;5;30mfor ada/);
  assert.match(over, /for nobody/);
  assert.match(over, /\x1b\]1337;File=inline=1;width=4;height=2;preserveAspectRatio=1:iVBOR/);
  assert.match(seen(l), /\{"pasted":"two\\nlines"\}/);
  assert.match(seen(l), /"theme":"light"/);
});

test("an overlay that comes up during a turn leaves the full screen in place", async (t) => {
  const l = await lab(t, [{ calls: [["over", {}]] }, { say: "after the overlay" }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ tui: { screen: "fullscreen" } }),
  );
  const file = module(
    l,
    `pi.registerTool({ name: "over", description: "d", parameters: pi.z.object({}), execute: async (id, params, signal, onUpdate, ctx) => {
  await ctx.ui.custom((ui, theme, keys, done) => ({ render: () => ["OVERLAY"], handleInput: () => done() }), { overlay: true });
  return { content: [{ type: "text", text: "closed" }] };
} });`,
  );
  const r = await l.type(
    [
      ["› ", "go\r"],
      ["OVERLAY", "x"],
      ["tokens", "\x04"],
    ],
    "-e",
    file,
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /OVERLAY[^]*after the overlay/);
  assert.equal(r.out.split("\x1b[?1049l").length, 2, "left once, at the end");
});

test("kitty gets the picture in its own way", async (t) => {
  const l = await lab(t, []);
  const file = module(
    l,
    `pi.registerCommand("show", { handler: async (args, ctx) => {
  await ctx.ui.custom((ui, theme, keys, done) => ({ render: (w) => ["PICTURE", ...new Image("iVBORw0KGgo=", "image/png").render(w)], handleInput: () => done() }));
} });`,
  );
  const r = await l.type(
    [
      ["› ", "/show\r"],
      ["PICTURE", "x"],
      ["› ", "\x04"],
    ],
    "-e",
    file,
    { KITTY_WINDOW_ID: "1" },
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /\x1b_Ga=T,f=100,c=40,r=10,C=1,q=2,m=0;iVBORw0KGgo=\x1b\\/);
});

test("a view lends the terminal to a program", async (t) => {
  const l = await lab(t, []);
  const file = module(
    l,
    `pi.registerCommand("lend", { handler: async (args, ctx) => {
  await ctx.ui.custom((ui, theme, keys, done) => ({
    render: () => ["PRESS"],
    handleInput: async () => {
      await ui.suspend(() => spawnSync("sh", ["-c", 'printf "WHO? "; read x; printf "GOT-%s;\\\\n" "$x"'], { stdio: "inherit" }));
      const bun = globalThis.Bun;
      if (bun) await ui.suspend(() => bun.spawn(["sh", "-c", "echo BUN-$((1+1))"], { stdin: "inherit", stdout: "inherit" }).exited);
      note({ back: true, bun: !!bun });
      done();
    },
  }));
} });`,
  );
  const r = await l.type(
    [
      ["› ", "/lend\r"],
      ["PRESS", "x"],
      ["WHO? ", "bob\n"],
      ["GOT-bob;", ""],
      ["› ", "\x04"],
    ],
    "-e",
    file,
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /GOT-bob;/);
  assert.match(seen(l), /"back":true/);
  if (/"bun":true/.test(seen(l))) assert.match(r.out, /BUN-2/);
});

test("steps left are brought up again, with todo.reminders", async (t) => {
  const steps = { op: "init", items: ["write the thing"] };
  const done = { op: "done", task: "write the thing" };
  const l = await lab(t, [
    { calls: [["todo", steps]] },
    { say: "stopping early" },
    { calls: [["todo", done]] },
    { say: "all done" },
  ]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ todo: { reminders: true } }),
  );
  const file = module(
    l,
    `pi.on("todo_reminder", (e) => note({ reminded: e.todos, attempt: e.attempt, of: e.maxAttempts }));`,
  );
  const r = await l.pipe("go\n", "-e", file);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked.length, 4, r.out);
  assert.match(l.asked[2].body.messages.at(-1).content, /not done:\n- write the thing/);
  assert.match(
    seen(l),
    /\{"reminded":\[\{"content":"write the thing","status":"in_progress"\}\],"attempt":1,"of":3\}/,
  );
});

test("a module answers the plan review while the editor is open", async (t) => {
  const l = await lab(t, [{ say: "THE PLAN" }, { say: "carried out" }]);
  const editor = join(l.root, "editor.sh");
  writeFileSync(editor, "#!/bin/sh\necho EDITING > /dev/tty\nsleep 20\n", { mode: 0o755 });
  const file = module(
    l,
    `pi.on("plan_review_requested", (e, ctx) => { setTimeout(() => note({ took: ctx.resolvePlanReview(e.reviewId, "execute") }), 900); });
pi.on("plan_review_resolved", (e) => note({ choice: e.choice, by: e.by }));`,
  );
  const r = await l.type(
    [
      ["› ", "/plan make it\r"],
      ["THE PLAN", ""],
      ["› ", "/plan-review\r"],
      ["EDITING", ""],
      ["carried out", ""],
      ["› ", "\x04"],
    ],
    "-e",
    file,
    { EDITOR: editor, VISUAL: editor },
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(seen(l), /\{"choice":"execute","by":"extension"\}/);
});

test("a link of a claimed scheme is handed to its module", async (t) => {
  const l = await lab(t, [{ say: "see [Go on](cc:open/1) and [web](https://example.com)" }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ extensionRenderers: { assistantText: true } }),
  );
  const file = module(
    l,
    `pi.registerLinkScheme("cc");
pi.on("link_activate", async ({ url, scheme }, ctx) => note({ url, scheme, can: ctx.ui.getLinkClicksAvailable() }));`,
  );
  const r = await l.type(
    [
      ["› ", "hi\r"],
      ["example.com", ""],
      ["› ", "\x1bo"],
      ["Open which link?", "1\r"],
      ["› ", "\x04"],
    ],
    "-e",
    file,
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(seen(l), /\{"url":"cc:open\/1","scheme":"cc","can":true\}/);
});

test("the cache is warmed while the person thinks, unless a module says stop", async (t) => {
  const l = await lab(t, [{ say: "first" }, { say: "." }, { say: "." }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ providers: { cacheWarming: "idle" }, cache: { warmEvery: 1, warmMost: 5 } }),
  );
  const file = module(
    l,
    `let n = 0;
pi.on("cache_warming_decision", (e) => { note(e); return ++n > 2 ? { action: "stop" } : undefined; });`,
  );
  const r = await l.type(
    [
      ["› ", "hi\r"],
      ["first", ""],
      ["› ", ""],
      ["NEVER-SHOWN", ""],
    ],
    "-e",
    file,
  );
  assert.equal(l.asked.length, 3, r.out + seen(l));
  assert.equal(l.asked[1].body.max_tokens ?? l.asked[1].body.max_completion_tokens, 1);
  assert.deepEqual(l.asked[1].body.messages, l.asked[0].body.messages);
  assert.equal(seen(l).split("\n").filter(Boolean).length, 3);
});
