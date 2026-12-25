// Each key of keybindings.yml moved to another chord, and what that chord then does.
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const alt = (letter) => String.fromCharCode(27) + letter;
const bind = (l, table) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  const yml = Object.entries(table).map(([action, letter]) => `${action}: Alt+${letter}\n`);
  writeFileSync(join(l.root, "config", "keybindings.yml"), yml.join(""));
};

test("every editing action does its work from another chord", async (t) => {
  const l = await lab(t, [{ say: "first" }, { say: "second" }, { say: "third" }]);
  bind(l, {
    "tui.editor.cursorLeft": "h",
    "tui.editor.cursorRight": "l",
    "tui.editor.cursorLineStart": "a",
    "tui.editor.cursorLineEnd": "e",
    "tui.editor.cursorUp": "p",
    "tui.editor.cursorDown": "q",
    "tui.editor.deleteCharBackward": "x",
    "tui.editor.deleteCharForward": "d",
    "tui.editor.deleteWordBackward": "w",
    "tui.editor.deleteToLineEnd": "k",
    "tui.input.newLine": "n",
    "tui.input.submit": "s",
    "tui.input.tab": "t",
    "app.editor.external": "g",
  });
  const editor = join(l.root, "editor.sh");
  writeFileSync(editor, '#!/bin/sh\nprintf "from the editor" > "$1"\n', { mode: 0o755 });
  const typed = [
    "abc",
    alt("h"),
    "X", // abXc
    alt("a"),
    "S", // SabXc
    alt("e"),
    "E",
    alt("h"),
    alt("d"), // SabXc
    alt("x"), // SabX
    " word",
    alt("w"), // "SabX "
    alt("a"),
    alt("l"),
    alt("k"), // S
    alt("n"),
    "two",
    alt("s"),
  ].join("");
  const r = await l.type(
    [
      [PROMPT, typed],
      // Up brings back what was sent, down leaves it again.
      ["first", alt("p") + alt("q") + "plain" + alt("s")],
      ["second", "/hel" + alt("t") + alt("s")],
      ["/model", alt("g")],
      ["from the editor", alt("s")],
      ["third", "\x04"],
    ],
    { EDITOR: editor, VISUAL: editor },
  );
  assert.equal(r.code, 0, r.err + r.out);
  const said = l.asked.map((a) => a.body.messages.at(-1).content);
  assert.deepEqual(said, ["S\ntwo", "plain", "from the editor"]);
});

test("Ctrl-T hides and shows thoughts on the inline screen", async (t) => {
  const l = await lab(t, []);
  const r = await l.type([
    [PROMPT, "\x14"],
    ["thoughts hidden", "\x14"],
    ["thoughts shown", "\x04"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
});

test("the chords of commands run them", async (t) => {
  const l = await lab(t, []);
  bind(l, {
    "app.thinking.toggle": "h",
    "app.links.hint": "i",
    "app.plan.toggle": "j",
    "app.session.tree": "t",
    "app.tools.expand": "e",
    "app.retry": "r",
    "app.agents.hub": "u",
    "app.stt.toggle": "y",
    "app.live.toggle": "v",
    "app.model.cycleForward": "f",
  });
  const steps = [
    [PROMPT, alt("h")],
    ["thoughts hidden", alt("i")],
    ["no link in the replies", alt("j")],
    ["plan mode", alt("t")],
  ];
  const r = await l.type([...steps, [PROMPT, "\x04"]]);
  assert.equal(r.code, 0, r.err + r.out);
  const answers = {
    e: /has answered/,
    r: /was asked yet/,
    u: /at work/,
    y: /cannot record|starting/,
    v: /\/live ends it/,
    f: /"cycle"/,
  };
  for (const [letter, said] of Object.entries(answers)) {
    const one = await l.type([
      [PROMPT, alt(letter)],
      [PROMPT, "\x04"],
    ]);
    assert.match(one.out, said, `Alt+${letter}`);
  }
});
