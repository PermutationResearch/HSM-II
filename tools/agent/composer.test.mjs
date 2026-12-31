// `composer.*` and `paste.*`, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync, chmodSync } from "node:fs";
import { join } from "node:path";

import { lab, typing } from "./chat-bench.mjs";

const PROMPT = "› ";
const set = (l, more) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(more));
};
const paste = (text) => `\x1b[200~${text}\x1b[201~`;

test("each composer shape draws its own chrome around the line", async (t) => {
  const marks = {
    box: /╭─ [^\r]*╮[^]*╰─[^\r]* [^]*─╯/,
    band: /main[^\r]*\r\n[^\r]*╰─/,
    rule: /── [^\r]*main[^\r]*\r\n[^\r]*❯ /,
    claude: /─+[^]*❯ [^]*───/,
    pi: /─+[^\r]*\r\n[^\r]* [^]*───/,
    field: /\x1b\[48;5;236m▐ /,
    rail: /▎ /,
    borderless: /❯ \r\n/,
    "no-such/shape": /╭─/,
  };
  for (const [shape, drawn] of Object.entries(marks)) {
    const l = await lab(t, []);
    set(l, { composer: { shape } });
    const r = await l.type([
      ["main", "", 0.5],
      ["", "\x04"],
    ]);
    assert.equal(r.code, 0, `${shape}: ${r.err}${r.out}`);
    assert.match(r.out, drawn, shape);
  }
});

test("an extension draws the shape it registers, and setShape picks it", async (t) => {
  const l = await lab(t, []);
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "extensions", "dock.js"),
    `export default function (pi) {
  pi.registerComposerShape({
    id: "acme/dock", label: "Dock", gutter: "❯ ", sideWidth: () => 0,
    top: (cx) => "=".repeat(cx.width - 1),
    row: (cx) => [cx.gutter + cx.text + cx.pad],
    bottom: () => "-- docked --",
  });
  pi.on("session_start", (_e, ctx) => ctx.ui.composer.setShape("acme/dock"));
}
`,
  );
  const r = await l.type([
    ["docked", "typed here", 0.5],
    ["typed here", "\x15", 0.5],
    ["", "\x04", 0.5],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /={20,}\r\n❯ typed here/);
});

test("a large paste is asked about, and a very large one goes to a file", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }, { say: "three" }]);
  set(l, { paste: { largeMenuThreshold: 3, autoFileThreshold: 6 } });
  const lines = (word, n) => Array.from({ length: n }, (_, k) => `${word}${k}`).join("\r");
  const r = await l.type([
    [PROMPT, paste(lines("few", 3))],
    ["3 lines pasted", "1"],
    ["```", "\r", 0.5],
    ["one", paste(lines("tagged", 4))],
    ["4 lines pasted", "2"],
    ["</paste>", "\r", 0.5],
    ["two", paste(lines("huge", 8))],
    ["paste-", "\r", 0.8],
    ["three", "\x04", 0.5],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const sent = l.asked.map((a) => a.body.messages.at(-1).content);
  assert.match(sent[0], /```\nfew0\nfew1\nfew2\n```/);
  assert.match(sent[1], /<paste>\ntagged0[^]*tagged3\n<\/paste>/);
  assert.match(sent[2], /<file path=[^>]*paste-\d+\.txt">\nhuge0[^]*huge7/);
});

test("predictions: one at a time, the one the draft begins, only when asked for", async (t) => {
  const l = await lab(t, [{ say: "It is fixed." }, { say: "run the tests\nshow the diff" }]);
  set(l, { composer: { predictions: true, predictionAlternatives: true } });
  const r = await l.type([
    [PROMPT, "fix it\r"],
    ["run the tests", "sh", 0.5],
    ["ow the diff", "\t"],
    ["show the diff", "\x03", 0.5],
    ["", "\x03\x04", 0.5],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(l.asked[1].body.messages[0].content, /up to 4, the likeliest first/);
});

test("the status line has omp's vim and pr segments, the rate if asked, and the shapes keep it", async (t) => {
  const l = await lab(t, [{ think: "a b c", say: "done" }]);
  const bin = join(l.root, "bin");
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, "gh"), "#!/bin/sh\necho 41\n");
  chmodSync(join(bin, "gh"), 0o755);
  set(l, {
    tui: { vimMode: true },
    composer: { tokenRate: true },
    statusLine: { leftSegments: ["vim", "pr"], rightSegments: [] },
  });
  const r = await l.type(
    [
      ["INSERT", "go\r"],
      ["tok/s", "\x1b", 0.5],
      ["NORMAL", "i", 0.5],
      ["INSERT", "\x04", 0.5],
    ],
    { PATH: `${bin}:${process.env.PATH}` },
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /PR #41/);
});

test("tui.imeSafeCursor leaves nothing after the text that is typed", async (t) => {
  for (const imeSafeCursor of [false, true]) {
    const l = await lab(t, []);
    set(l, { composer: { shape: "box" }, tui: { imeSafeCursor } });
    const r = await l.type([
      ["main", "", 0.5],
      ["", "\x04"],
    ]);
    assert.equal(r.code, 0, r.err + r.out);
    assert.match(r.out, /╰─/);
    // On a 60-column terminal the accent-coloured edge starts at column 59.
    assert.equal(/╰─[^\r]*\x1b\[59G\x1b\[3[1-6]m─╯/.test(r.out), !imeSafeCursor, r.out);
  }
});

test("the frame takes the chat's accent, and Vim's mode over it", async (t) => {
  const l = await lab(t, []);
  set(l, {
    composer: { shape: "box" },
    statusLine: { sessionAccent: true },
    chat: { vim: true },
  });
  const r = await l.type([
    ["main", "", 0.5],
    ["", "\x1b", 0.5],
    ["", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /\x1b\[3[1-6]m╭─/);
  assert.match(r.out, /\x1b\[33m╭─/);
});

test("with Vim mode the answer to a question is typed with Vim keys, also beside choices", async (t) => {
  const l = await lab(t, [
    { calls: [["ask", { question: "Which colour?", choices: ["red", "blue"] }]] },
    { say: "noted" },
  ]);
  set(l, { tui: { vimMode: true } });
  const r = await l.type([
    ["› ", "go\r"],
    ["Which colour?", "xteal", 0.5],
    // Escape, to the start, delete the character there.
    ["xteal", "\x1b", 0.5],
    ["", "0x\r", 0.8],
    ["noted", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(JSON.stringify(l.asked[1].body.messages), /teal/);
  assert.doesNotMatch(JSON.stringify(l.asked[1].body.messages), /xteal/);
});

test("Blood Chat predictions default to four choices and Tab cycles without sending", async (t) => {
  const choices = ["run tests", "inspect logs", "show changes", "open docs"];
  const l = await lab(t, [
    { say: "Ready." },
    { say: [choices[0], ...choices, "ignore this fifth option"].join("\n") },
  ]);
  const r = await l.type(
    [
      [PROMPT, "fix it\r"],
      [choices[0], "\t"],
      ...choices.map((choice) => [choice, "\t"]),
      [choices[0], "\x03", 0.5],
      ["", "\x03\x04", 0.5],
    ],
    { BTERM_CHAT_WINDOW: "1" },
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked.length, 2);
  const prediction = l.asked[1].body;
  assert.equal(prediction.model, l.asked[0].body.model);
  assert.equal(prediction.tools?.length ?? 0, 0);
  assert.match(prediction.messages[0].content, /up to 4, the likeliest first/);
  assert.ok(prediction.messages.some((m) => m.role === "assistant" && m.content === "Ready."));
});

test("Blood Chat honors a single prediction preference", async (t) => {
  const l = await lab(t, [{ say: "Ready." }, { say: "run tests" }]);
  set(l, { composer: { predictionAlternatives: false } });
  const r = await l.type(
    [
      [PROMPT, "fix it\r"],
      ["run tests", "\x03", 0.5],
      ["", "\x03\x04", 0.5],
    ],
    { BTERM_CHAT_WINDOW: "1" },
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(l.asked[1].body.messages[0].content, /the single likeliest one/);
});

for (const app of [true, false]) {
  test(
    app ? "Blood Chat honors the predictions opt-out" : "standalone predictions stay opt-in",
    async (t) => {
      const l = await lab(t, [{ say: "Ready." }]);
      if (app) set(l, { composer: { predictions: false } });
      const r = await l.type(
        [
          [PROMPT, "fix it\r"],
          ["Ready.", "\x03", 1],
          ["", "\x03\x04", 0.5],
        ],
        { BTERM_CHAT_WINDOW: app ? "1" : "0" },
      );
      assert.equal(r.code, 0, r.err + r.out);
      assert.equal(l.asked.length, 1);
    },
  );
}

test("Blood Chat TSP shows AI ghost text, accepts Right and cycles Tab over the active conversation", async (t) => {
  const steps = [1, 2, 3, 4].flatMap((n) => [
    { say: "done " + n },
    { say: "test choice " + n + "\ninspect logs" },
  ]);
  const l = await lab(t, steps);
  Object.assign(l.env, {
    TERM_PROGRAM: "BloodTerminal",
    BTERM_CHAT_WINDOW: "1",
    BTERM_OMP_HOME: "1",
    BTERM_OMP_TSP: "1",
  });
  const ui = await typing(t, l, "chat", l.src, "--engine", "local", "--model", "m", "--url", l.url);
  await ui.see(/"k":"editor"/);
  for (const n of [1, 2, 3, 4]) {
    ui.type("task number " + n + "\r");
    await ui.see(new RegExp('"ghost":"test choice ' + n + '"'));
  }
  assert.ok(
    l.asked[7].body.messages.some((m) => m.role === "user" && m.content.includes("task number 1")),
  );
  ui.type("ins");
  await ui.see(/"ghost":"pect logs"/);
  ui.type("\x1b[C");
  await ui.see(/"text":"inspect logs"/);
  ui.type("\t");
  await ui.see(/"text":"test choice 4"/);
  assert.equal(l.asked.length, 8);
  ui.type("\x15/quit\r");
});
