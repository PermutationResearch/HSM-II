// How the screen and its keys follow the settings.
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { stripVTControlCharacters } from "node:util";
import { lab } from "./chat-bench.mjs";

const settings = (l, value, keys) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
  if (keys) writeFileSync(join(l.root, "config", "keybindings.yml"), keys);
};
const said = (l, n = 0) => l.asked[n].body.messages.at(-1).content;

test("confirmClear and confirmExit want a second press, and cleared text comes back", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  settings(l, { input: { confirmClear: "double", confirmExit: "double" } });
  const r = await l.type([
    ["› ", "keep me\x03"],
    ["Ctrl-C again clears", "\x03"],
    ["› ", "\x1b[A\r"],
    ["ok", "\x04"],
    ["again leaves", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(said(l), "keep me");
});

test("exit before the first message leaves, without asking the model", async (t) => {
  const l = await lab(t, []);
  const r = await l.type([["› ", "Quit\r"]]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked.length, 0);
});

test("a command's name alone runs it, and twice once there is talk", async (t) => {
  const l = await lab(t, [{ say: "answer" }]);
  settings(l, { input: { bareSlashCommands: true, continueShortcuts: ["c"] } });
  const r = await l.type([
    ["› ", "todo\r"],
    ["no list", "hi\r"],
    ["answer", "todo\r"],
    ["send it again", "\r"],
    ["no list", "c\r"],
    ["› ", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked.length, 2);
  assert.match(said(l, 1), /Go on\./);
});

test("Escape twice on an empty line opens the tree", async (t) => {
  const l = await lab(t, [{ say: "answer" }]);
  settings(l, { doubleEscapeAction: "tree" });
  const r = await l.type([
    ["› ", "hi\r"],
    ["answer", "\x1b\x1b"],
    ["Go to", "\x1b"],
    ["› ", "\x04"],
  ]);
  assert.match(r.out, /Go to/, r.err + r.out);
});

test("keybindings.yml moves editing keys and commands, and says what it cannot", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  settings(
    l,
    {},
    "tui.input.submit: Alt+S\ntui.editor.deleteToLineStart: [Alt+U]\napp.plan.toggle: Alt+Shift+P\napp.nothing: ctrl+x\napp.history.search: ctrl+shift+f\n",
  );
  const r = await l.type([
    ["› ", "\x1bP"],
    ["plan mode", "junk\x15\x1bu"],
    ["› ", "one\r\x1bs"],
    ["ok", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked.length, 1);
  assert.match(said(l), /one$/);
  assert.doesNotMatch(said(l), /junk/);
  assert.match(r.out, /app\.nothing: there is no such action/);
  assert.match(r.out, /cannot tell ctrl\+shift\+f apart/);
});

test("statusLine presets, own segments, separators and ascii symbols", async (t) => {
  const l = await lab(t, []);
  settings(l, {
    statusLine: {
      leftSegments: ["model", "path", "nothing"],
      rightSegments: ["pi"],
      separator: "slash",
    },
  });
  const own = await l.type([["\u203a ", "\x04"]]);
  assert.match(own.out, /m \/ src {10,}/, own.err + own.out);
  assert.match(own.out, /there is no segment nothing/);
  settings(l, { statusLine: { preset: "minimal" }, symbolPreset: "ascii" });
  const minimal = await l.type([["\u203a ", "\x04"]]);
  assert.match(minimal.out, /src > main \+1/, minimal.out);
});

test("theme.dark and colorBlindMode colour what is said", async (t) => {
  const l = await lab(t, []);
  settings(l, { theme: { dark: "light" } });
  const light = await l.type([
    ["\u203a ", "/nonsense\r"],
    ["/help", "\x04"],
  ]);
  assert.match(light.out, /\x1b\[38;5;/, light.out);
  settings(l, { colorBlindMode: true });
  const blind = await l.type([
    ["\u203a ", "/nonsense\r"],
    ["/help", "\x04"],
  ]);
  assert.match(blind.out, /\x1b\[38;5;/, blind.out);
  // One of omp's own names, in our colours: red for a light background.
  settings(l, { theme: { dark: "light-zenith" } });
  const named = await l.type([
    ["\u203a ", "/nonsense\r"],
    ["/help", "\x04"],
  ]);
  assert.match(named.out, /\x1b\[38;5;160m/, named.out);
});

test("the title, progress and spinner follow the settings", async (t) => {
  const l = await lab(t, [{ say: "answer" }]);
  settings(l, {
    tui: { titlePrefix: "P ", motion: "none" },
    terminal: { showProgress: true, programStatus: false },
  });
  const r = await l.type([
    ["› ", "hi" + String.fromCharCode(13)],
    ["answer", String.fromCharCode(4)],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /\x1b\]2;P . hi/);
  assert.match(r.out, /\x1b\]9;4;3/);
  // A session timestamp such as 075011 can contain the same digits as OSC 7501.
  assert.doesNotMatch(r.out, /\x1b\]7501;/);
});

test("disabledExtensions, the extensions setting and --no-extensions", async (t) => {
  const l = await lab(t, []);
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  const module = (name) =>
    `import { writeFileSync } from "node:fs";\nexport default () => writeFileSync(${JSON.stringify(join(l.root, "loaded-"))} + "${name}", "");`;
  writeFileSync(join(l.root, "config", "extensions", "one.ts"), module("one"));
  writeFileSync(join(l.root, "config", "extensions", "two.ts"), module("two"));
  writeFileSync(join(l.root, "config", "more.ts"), module("more"));
  settings(l, {
    extensions: [join(l.root, "config", "more.ts")],
    disabledExtensions: ["extension-module:two", "extension-module:one"],
    enabledExtensions: ["extension-module:one"],
  });
  const r = await l.type([["› ", String.fromCharCode(4)]]);
  const loaded = (name) => existsSync(join(l.root, `loaded-${name}`));
  assert.deepEqual(
    [loaded("one"), loaded("more"), loaded("two")],
    [true, true, false],
    r.err + r.out,
  );
  for (const name of ["one", "more"]) rmSync(join(l.root, `loaded-${name}`));
  const bare = await l.type(
    [["› ", String.fromCharCode(4)]],
    "--no-extensions",
    "-e",
    join(l.root, "config", "extensions", "one.ts"),
  );
  assert.deepEqual(
    [loaded("one"), loaded("more"), loaded("two")],
    [true, false, false],
    bare.err + bare.out,
  );
});

test("a rule of a pack with a condition stops the answer that breaks it", async (t) => {
  const l = await lab(t, [{ say: "var x = 1" }, { say: "let x = 1" }]);
  const rules = join(l.root, "config", "packs", "demo", "rules");
  mkdirSync(rules, { recursive: true });
  writeFileSync(
    join(rules, "novar.md"),
    "---" +
      String.fromCharCode(10) +
      "condition: 'var '" +
      String.fromCharCode(10) +
      "---" +
      String.fromCharCode(10) +
      "Use let, never var." +
      String.fromCharCode(10),
  );
  const r = await l.type([
    ["› ", "write it" + String.fromCharCode(13)],
    ["let x", String.fromCharCode(4)],
  ]);
  assert.equal(l.asked.length, 2, r.err + r.out);
  assert.match(JSON.stringify(l.asked[1].body.messages), /Use let, never var/);
  assert.doesNotMatch(JSON.stringify(l.asked[0].body.messages), /Use let, never var/);
});

const noted = (l, name) => {
  writeFileSync(
    join(l.root, `${name}.ts`),
    `import { writeFileSync } from "node:fs";
export default () => writeFileSync(${JSON.stringify(join(l.root, "loaded-"))} + "${name}", "");`,
  );
  return join(l.root, `${name}.ts`);
};

test("--hook loads like -e, and --trusted-extension loads exactly its files", async (t) => {
  const l = await lab(t, []);
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "extensions", "found.ts"),
    readFileSync(noted(l, "found"), "utf8"),
  );
  const end = [["› ", String.fromCharCode(4)]];
  const loaded = (name) => existsSync(join(l.root, `loaded-${name}`));
  await l.type([...end], "--hook", noted(l, "hooked"));
  assert.deepEqual([loaded("hooked"), loaded("found")], [true, true]);
  rmSync(join(l.root, "loaded-found"));
  const exact = await l.type([...end], "--trusted-extension", noted(l, "trusted"));
  assert.deepEqual([loaded("trusted"), loaded("found")], [true, false], exact.err + exact.out);
  const both = await l.pipe(
    "",
    "--trusted-extension",
    noted(l, "trusted"),
    "-e",
    noted(l, "hooked"),
  );
  assert.notEqual(both.code, 0);
  assert.match(both.err + both.out, /cannot go with/);
  const gone = await l.pipe("", "--trusted-extension", join(l.root, "none.ts"));
  assert.match(gone.err + gone.out, /full path of a file/);
});

test("--motion, --spinner-interval and --hide-thinking", async (t) => {
  const step = { think: "quiet-musing", say: "answer" };
  const l = await lab(t, [step, step]);
  const ask = () => [
    ["› ", "hi" + String.fromCharCode(13)],
    ["answer", String.fromCharCode(4)],
  ];
  settings(l, { chat: { hide_thinking: false } });
  const still = await l.type(ask(), "--motion", "none", "--hide-thinking");
  // The shimmer can insert ANSI color boundaries inside the status text.
  assert.match(stripVTControlCharacters(still.out), /· 0s · Ctrl-C stops/);
  assert.doesNotMatch(still.out, /quiet-musing.*\n/);
  const zero = await l.type(ask(), "--spinner-interval", "0", "--max-fps", "5");
  assert.match(stripVTControlCharacters(zero.out), /· 0s · Ctrl-C stops/);
  assert.match(zero.out, /quiet-musing/);
});

test("token, rate and cache segments, and the arrows of a Nerd font", async (t) => {
  const l = await lab(t, [{ say: "answer" }]);
  settings(l, {
    symbolPreset: "nerd",
    statusLine: {
      leftSegments: ["token_in", "token_out", "cache_read", "cache_hit"],
      rightSegments: [],
      separator: "powerline",
    },
  });
  const r = await l.type([
    ["› ", "hi" + String.fromCharCode(13)],
    ["answer", ""],
    ["cached", String.fromCharCode(4)],
  ]);
  assert.ok(r.out.includes("in 100  out 7  cached 60  60% cached"), r.err + r.out);
});

test("tui.input.copy bound to a key copies the line to the clipboard", async (t) => {
  const l = await lab(t, []);
  settings(l, {}, "tui.input.copy: Alt+U\n");
  const r = await l.type([
    ["› ", "take this\x1bu"],
    ["copied 9 characters", "\x15\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(r.out.includes(`\x1b]52;c;${Buffer.from("take this").toString("base64")}\x07`));
});
