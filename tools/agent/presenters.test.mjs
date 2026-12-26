// How modules draw the transcript (presenters and reply renderers), through a
// real chat.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";

async function drawn(t, config) {
  const l = await lab(t, [
    {
      calls: [
        ["read", { path: "secret.txt" }],
        ["bash", { command: "echo shown" }],
        ["read", { path: "a.txt" }],
      ],
    },
    { say: "done" },
  ]);
  writeFileSync(join(l.src, "secret.txt"), "hush\n");
  writeFileSync(join(l.src, "a.txt"), "kept\n");
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  writeFileSync(
    join(l.root, "config", "extensions", "draw.ts"),
    `export default (pi) => pi.registerTranscriptPresenter((block) => {
  if (block.args.path === "secret.txt") return "hidden";
  if (block.toolName === "bash") return { compact: { label: "ran a command", rows: [[{ text: "row " }, { text: "one" }]] } };
  return undefined;
});\n`,
  );
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["done", "\x04", 1.2],
    ],
    "--approve",
    "never",
  );
  assert.equal(r.code, 0, r.err + r.out);
  return r.out;
}

test("a presenter hides one call and draws another in its own words", async (t) => {
  const out = await drawn(t, { extensionRenderers: { transcriptPresenters: true } });
  assert.doesNotMatch(out, /secret\.txt/);
  assert.match(out, /ran a command/);
  assert.match(out, /row one/);
  assert.match(out, /a\.txt/);
});

test("with the setting off no presenter is asked", async (t) => {
  const out = await drawn(t, {});
  assert.match(out, /secret\.txt/);
  assert.doesNotMatch(out, /ran a command/);
});

test("a presenter is asked about ! runs, and refreshTranscript draws the talk again", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "echo from-the-call" }]] },
    { say: "done" },
  ]);
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ extensionRenderers: { transcriptPresenters: true } }),
  );
  writeFileSync(
    join(l.root, "config", "extensions", "fold.ts"),
    `export default (pi) => {
  let folded = false, id = "";
  pi.registerTranscriptPresenter((block) => {
    if (block.type === "message") return { compact: { label: "by hand: " + block.message.command, rows: [] } };
    if (block.type !== "toolCall") return undefined;
    id = block.id;
    return folded ? "hidden" : undefined;
  });
  pi.registerCommand("fold", { handler: async (args, ctx) => { folded = true; ctx.ui.refreshTranscript([id]); } });
};\n`,
  );
  const r = await l.type(
    [
      [PROMPT, "!echo mine\r"],
      ["by hand: echo mine", "go\r"],
      ["done", "/fold\r", 1],
      ["", "\x04", 2],
    ],
    "--yolo",
  );
  assert.equal(r.code, 0, r.err + r.out);
  const before = r.out.slice(0, r.out.indexOf("\x1b[3J"));
  const after = r.out.slice(r.out.indexOf("\x1b[3J"));
  assert.match(before, /echo from-the-call/);
  assert.match(after, /go[^]*done/);
  assert.doesNotMatch(after, /echo from-the-call/);
});

test("an assistant text renderer changes what is drawn, not what is kept", async (t) => {
  for (const [assistantText, shown] of [
    [true, /shouted: HELLO[^]*TAIL/],
    [false, /hello \{\{mark\}\}/],
  ]) {
    const l = await lab(t, [{ say: "hello {{mark}}" }, { say: "again" }]);
    mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
    writeFileSync(
      join(l.root, "config", "config.json"),
      JSON.stringify({ extensionRenderers: { assistantText } }),
    );
    writeFileSync(
      join(l.root, "config", "extensions", "shout.ts"),
      `export default (pi) => {
  pi.registerAssistantTextRenderer(() => { throw new Error("broken"); });
  pi.registerAssistantTextRenderer(({ text, streaming }) =>
    streaming ? undefined : "shouted: " + text.replace("{{mark}}", "").trim().toUpperCase() + " TAIL");
};\n`,
    );
    const r = await l.type([
      [PROMPT, "go\r"],
      ["tokens", "more\r", 1],
      ["tokens", "\x04", 1.2],
    ]);
    assert.equal(r.code, 0, r.err + r.out);
    assert.match(r.out, shown);
    const kept = l.asked[1].body.messages.find((m) => m.role === "assistant");
    assert.equal(kept.content, "hello {{mark}}");
  }
});

test("a skill asked for and a job that ended are blocks, and a presenter draws them", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "sleep 1", background: true, name: "napper" }]] },
    { say: "started" },
    { say: "tidied" },
  ]);
  mkdirSync(join(l.root, "config", "skills", "tidy"), { recursive: true });
  writeFileSync(join(l.root, "config", "skills", "tidy", "SKILL.md"), "Tidy up.");
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ extensionRenderers: { transcriptPresenters: true } }),
  );
  writeFileSync(
    join(l.root, "config", "extensions", "name.ts"),
    `export default (pi) => pi.registerTranscriptPresenter((block) =>
  block.type === "message" && block.message.customType === "skill-prompt"
    ? { compact: { label: "skill asked: " + block.message.content, rows: [] } }
    : undefined);\n`,
  );
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["started", "/tidy the shed\r", 3],
      ["tidied", "\x04", 1.2],
    ],
    "--yolo",
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /skill asked: the shed/);
  assert.match(r.out, /●[^\n]*job napper ended with 0/);
});

test("a reply renderer is asked while the block streams, and again after rerenderMessage", async (t) => {
  const l = await lab(t, [{ say: "one ", later: ["two"], wait: 1500 }]);
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ extensionRenderers: { assistantText: true } }),
  );
  writeFileSync(
    join(l.root, "config", "extensions", "live.ts"),
    `export default (pi) => {
  let mark = "old", at = 0;
  pi.registerAssistantTextRenderer(({ message, text, streaming }) => {
    at = message.timestamp;
    return (streaming ? "coming " : mark + " ") + text.trim().toUpperCase();
  });
  pi.registerCommand("flip", { handler: async (args, ctx) => { mark = "new"; ctx.ui.rerenderMessage(at); } });
};\n`,
  );
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", "/flip\r", 1],
    ["new ONE TWO", "\x04", 1],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  // The part that had come, then the whole in its place, then drawn anew.
  assert.match(r.out, /coming ONE[^]*\x1b\[\d+A\x1b\[J[^]*old ONE TWO[^]*new ONE TWO/);
});
