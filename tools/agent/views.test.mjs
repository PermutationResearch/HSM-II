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
const seen = (l) => (existsSync(join(l.root, "log")) ? readFileSync(join(l.root, "log"), "utf8") : "");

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
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify({ chat: { theme: "light" } }));
  const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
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
      note({ back: true });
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
});
