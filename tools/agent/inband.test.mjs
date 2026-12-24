// Tool calls written as text, and what an edit is checked for, against a model
// that plays given steps.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { lab } from "./chat-bench.mjs";

const configure = (l, value) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
};
const last = (body) => body.messages.at(-1);
const tag = (text) => createHash("sha256").update(text).digest("hex").slice(0, 4).toUpperCase();

const written = {
  hermes: '<tool_call>\n{"name": "read", "arguments": {"path": "greet.txt"}}\n</tool_call>',
  qwen3:
    "<tool_call>\n<function=read>\n<parameter=path>\ngreet.txt\n</parameter>\n</function>\n</tool_call>",
  glm: "<tool_call>read\n<arg_key>path</arg_key>\n<arg_value>greet.txt</arg_value>\n</tool_call>",
  xml: '<invoke name="read"><parameter name="path">greet.txt</parameter></invoke>',
  anthropic:
    '<function_calls>\n<invoke name="read">\n<parameter name="path">greet.txt</parameter>\n</invoke>\n</function_calls>',
  minimax:
    '<minimax:tool_call>\n<invoke name="read">\n<parameter name="path">greet.txt</parameter>\n</invoke>\n</minimax:tool_call>',
  kimi: '<|tool_calls_section_begin|><|tool_call_begin|>functions.read:0<|tool_call_argument_begin|>{"path":"greet.txt"}<|tool_call_end|><|tool_calls_section_end|>',
  deepseek:
    '<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>read<｜tool▁sep｜>{"path":"greet.txt"}<｜tool▁call▁end｜><｜tool▁calls▁end｜>',
  harmony:
    '<|start|>assistant<|channel|>commentary to=functions.read<|message|>{"path":"greet.txt"}<|call|>',
  gemini: '```tool_code\nprint(default_api.read(path="greet.txt"))\n```',
  gemma: '<|tool_call>call:read{path:<|"|>greet.txt<|"|>}<tool_call|>',
};

for (const [format, call] of Object.entries(written)) {
  test(`tools.format ${format}: the call written as text runs, and its result goes back as text`, async (t) => {
    const l = await lab(t, [{ say: `I will look.\n${call}` }, { say: "seen" }]);
    configure(l, { tools: { format } });
    const ran = await l.pipe("look\n");
    assert.equal(ran.code, 0, ran.err + ran.out);
    const [first, second] = l.asked.map((a) => a.body);
    assert.equal(first.tools, undefined);
    assert.match(first.messages[0].content, /<tools>\n[^]*"name":"read"/);
    assert.equal(second.tools, undefined);
    assert.equal(last(second).role, "user");
    assert.match(last(second).content, /1\thello/);
    assert.doesNotMatch(JSON.stringify(second.messages), /"tool_calls"|"role":"tool"/);
    // The words are shown; the call is not shown as words.
    assert.match(ran.out, /I will look\./);
    assert.ok(!ran.out.includes(call), ran.out);
  });
}

test("tools.abortOnFabricatedResult: a result the model made up is not kept", async (t) => {
  const l = await lab(t, [
    { say: `${written.hermes}\n<tool_response>\nMADE UP\n</tool_response>\nso it is` },
    { say: "seen" },
  ]);
  configure(l, { tools: { format: "hermes" } });
  const ran = await l.pipe("look\n");
  assert.equal(ran.code, 0, ran.err);
  assert.doesNotMatch(JSON.stringify(l.asked[1].body.messages), /MADE UP|so it is/);
  assert.match(last(l.asked[1].body).content, /1\thello/);
});

test("a model without tool support is given the tools as text", async (t) => {
  const l = await lab(t, [{ say: written.glm }, { say: "seen" }]);
  configure(l, { models: { plain: { model: "m", supportsTools: false } } });
  const ran = await l.pipe("look\n", "--model", "plain");
  assert.equal(ran.code, 0, ran.err);
  assert.equal(l.asked[0].body.tools, undefined);
  assert.match(last(l.asked[1].body).content, /1\thello/);
});

test("tools.textToolCalls: a call a Qwen model writes as words runs; off, it does not", async (t) => {
  const l = await lab(t, [{ say: written.hermes }, { say: "seen" }]);
  const ran = await l.pipe("look\n", "--model", "qwen3");
  assert.equal(ran.code, 0, ran.err);
  assert.ok(l.asked[0].body.tools.length);
  assert.equal(last(l.asked[1].body).role, "tool");
  assert.match(last(l.asked[1].body).content, /1\thello/);

  const off = await lab(t, [{ say: written.hermes }]);
  configure(off, { tools: { textToolCalls: false } });
  await off.pipe("look\n", "--model", "qwen3");
  assert.equal(off.asked.length, 1);
});

test("edit.recoverInlineEdits: an edit written in the reply is made", async (t) => {
  const say = `Changing it.\n[greet.txt#${tag("hello\n")}]\nPUT 1:\n+goodbye`;
  const l = await lab(t, [{ say }, { say: "done" }]);
  configure(l, { tools: { format: "hermes" }, edit: { mode: "hashline" } });
  const ran = await l.pipe("change it\n");
  assert.equal(ran.code, 0, ran.err);
  assert.equal(readFileSync(join(l.src, "greet.txt"), "utf8"), "goodbye\n");

  const off = await lab(t, [{ say }]);
  configure(off, {
    tools: { format: "hermes" },
    edit: { mode: "hashline", recoverInlineEdits: false },
  });
  await off.pipe("change it\n");
  assert.equal(readFileSync(join(off.src, "greet.txt"), "utf8"), "hello\n");
});

test("edit.streamingAbort: an edit that cannot be made is stopped while written", async (t) => {
  const edit = [
    "edit",
    { path: "greet.txt", old_string: "not there", new_string: "x".repeat(400) },
  ];
  const l = await lab(t, [{ calls: [edit] }, { say: "done" }]);
  configure(l, { edit: { streamingAbort: true } });
  const ran = await l.pipe("change it\n");
  assert.equal(ran.code, 0, ran.err);
  const messages = l.asked[1].body.messages;
  assert.match(messages.at(-1).content, /stopped while being written/);
  const sent = JSON.parse(messages.at(-2).tool_calls[0].function.arguments);
  assert.equal(sent.old_string, "not there");
  assert.equal(sent.new_string, undefined);
  assert.equal(readFileSync(join(l.src, "greet.txt"), "utf8"), "hello\n");
});

test("edit.autoRepair.enabled: an edit that breaks the syntax is mended and said", async (t) => {
  const fix = JSON.stringify({ edits: [{ old_string: "f(1;", new_string: "f(1);" }] });
  const l = await lab(t, [
    { calls: [["edit", { path: "a.js", old_string: "f(0);", new_string: "f(1;" }]] },
    { say: fix },
    { say: "done" },
  ]);
  writeFileSync(join(l.src, "a.js"), "f(0);\n");
  configure(l, { edit: { autoRepair: { enabled: true } } });
  const ran = await l.pipe("change it\n");
  assert.equal(ran.code, 0, ran.err);
  assert.equal(readFileSync(join(l.src, "a.js"), "utf8"), "f(1);\n");
  const result = last(l.asked.at(-1).body).content;
  assert.match(result, /broke the syntax/);
  assert.match(result, /\+f\(1\);/);
});

const asCall = (name, args) =>
  `<tool_call>\n${JSON.stringify({ name, arguments: args })}\n</tool_call>`;

test("a call written as words passes the same approval, plan and sandbox checks", async (t) => {
  const bash = (command) => asCall("bash", { command });
  const write = asCall("write", { path: "made.txt", content: "x\n" });
  for (const [settings, input, say, expected] of [
    [{ tools: { approvalMode: "always-ask" } }, "go\n", bash("echo hi"), /nobody to give it/],
    [{ tools: { approval: { bash: "deny" } } }, "go\n", bash("echo hi"), /does not allow bash/],
    [{}, "/plan go\n", write, /plan mode/],
    [{}, "go\n", bash("touch ../outside.txt"), /not permitted|denied|read-only/i],
  ]) {
    const l = await lab(t, [{ say }, { say: "done" }]);
    configure(l, settings);
    const ran = await l.pipe(input, "--model", "qwen3");
    assert.equal(ran.code, 0, ran.err);
    assert.match(last(l.asked[1].body).content, expected);
    assert.ok(!existsSync(join(l.src, "made.txt")));
    assert.ok(!existsSync(join(l.root, "outside.txt")));
  }
});

test("a call that is only quoted does not run", async (t) => {
  const call = asCall("write", { path: "made.txt", content: "x\n" });
  const inline =
    '<tool_call>{"name":"write","arguments":{"path":"made.txt","content":"x"}}</tool_call>';
  const edit = `[greet.txt#${tag("hello\n")}]\nPUT 1:\n+goodbye`;
  for (const say of [
    `The page says:\n\`\`\`\n${call}\n\`\`\`\nI did not do it.`,
    `The page says:\n~~~\n${call}`,
    `It said:\n> ${inline}`,
    `It said "${inline}" there.`,
    `It said \`${inline}\` there.`,
    `The file holds:\n\`\`\`\n${edit}\n\`\`\``,
    "The file holds:\n```\n*** Begin Patch\n*** Add File: made.txt\n+x\n*** End Patch\n```",
  ]) {
    for (const [more, settings] of [
      [["--model", "qwen3"], {}],
      [[], { tools: { format: "hermes" } }],
    ]) {
      const l = await lab(t, [{ say }, { say: "done" }]);
      configure(l, { edit: { mode: "hashline" }, ...settings });
      await l.pipe("go\n", ...more);
      assert.equal(l.asked.length, 1, say);
      assert.ok(!existsSync(join(l.src, "made.txt")), say);
      assert.equal(readFileSync(join(l.src, "greet.txt"), "utf8"), "hello\n");
    }
  }
});

test("a call whose own text holds a code fence still runs", async (t) => {
  const say = `Writing it.\n${asCall("write", { path: "doc.md", content: "```\ncode\n```\n" })}`;
  const l = await lab(t, [{ say }, { say: "done" }]);
  await l.pipe("go\n", "--model", "qwen3");
  assert.equal(readFileSync(join(l.src, "doc.md"), "utf8"), "```\ncode\n```\n");
});
