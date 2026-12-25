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
