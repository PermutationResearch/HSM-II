import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { bloodChatPolicy, compactPolicy } from "./compact.js";

const root = "/tmp/review + $1/π";
const chat = bloodChatPolicy(root);
const ours = { role: "system", content: chat };
const user = { role: "user", content: chat };
const policy = { role: "developer", content: "Do not modify files." };
const tools = [{ type: "function", function: { name: "read", description: chat } }];

test("real Blood chat policy compresses without changing project instructions, tools or history", () => {
  const source = readFileSync(new URL("../../agent/chat.blood", import.meta.url), "utf8");
  const template = source.match(/let ours = "([^"]+)"/)[1];
  const rules = readFileSync(new URL("../../agent/run.blood", import.meta.url), "utf8");
  const repair = rules.match(/pub fn repair_rules\(\) -> str \{ "(.*)" \}/)[1];
  const marker = "\n\n$" + "{repair_rules()}";
  assert.ok(template.endsWith(marker));
  const rendered = template
    .slice(0, -marker.length)
    .replace("${k.root}", () => root)
    .replace("$$TMPDIR", () => "$TMPDIR");
  assert.equal(rendered, chat);
  const suffix = "\n\n" + repair + "\n\nHow to speak: Test.\n\n" + chat;
  const input = { messages: [{ ...ours, content: rendered + suffix }, policy, user, ours], tools };
  const saved = structuredClone(input);
  const result = compactPolicy(input);
  const text = result.messages[0].content;
  assert.ok(text.length - suffix.length < chat.length * 0.8);
  assert.ok(text.includes(root));
  assert.ok(text.endsWith(suffix));
  assert.match(text, /Reuse results unless stale or unclear/);
  assert.match(
    text,
    /Read named files directly each turn before editing. Never probe directories with read/,
  );
  assert.match(text, /NEVER reread or grep to confirm an edit with verified read-back/);
  assert.match(text, /Run relevant checks/);
  assert.match(text, /only offered tools/);
  assert.match(text, /confined to the project or \$TMPDIR/);
  assert.match(text, /never bypass/);
  assert.match(text, /Never undo or overwrite/);
  assert.match(text, /code_search and code_grep/);
  assert.match(text, /Never weaken, skip or delete/);
  assert.match(text, /Commit or push only when asked/);
  assert.strictEqual(result.tools, tools);
  assert.deepEqual(result.messages.slice(1), [policy, user, ours]);
  assert.deepEqual(input, saved);
  assert.strictEqual(compactPolicy(result), result);
});

test("exact repeated defaults collapse only across adjacent messages with matching roles", () => {
  const other = { ...ours, role: "developer" };
  const named = { ...ours, name: "owner" };
  const input = { messages: [ours, { ...ours }, ours, other, named, ours, user] };
  assert.deepEqual(compactPolicy(input).messages.slice(1), [other, named, ours, user]);
  for (const suffix of ["Keep the owner's rule.", chat]) {
    const custom = { ...ours, content: chat + "\n\n" + suffix };
    assert.deepEqual(compactPolicy({ messages: [custom, custom, user] }).messages.slice(1), [
      custom,
      user,
    ]);
  }
});

test("Responses instructions and structured policy blocks preserve roles and annotations", () => {
  const block = { type: "input_text", text: chat, cache_control: { type: "ephemeral" } };
  const data = { type: "text", text: chat };
  const input = [{ role: "developer", content: [block, data] }, user];
  const result = compactPolicy({ input });
  assert.equal(result.input[0].role, "developer");
  assert.equal(result.input[0].content[0].text, compactPolicy({ instructions: chat }).instructions);
  assert.strictEqual(result.input[0].content[0].cache_control, block.cache_control);
  assert.strictEqual(result.input[0].content[1], data);
  assert.strictEqual(result.input[1], user);
});

test("unknown defaults, custom policy and provider-managed history pass through unchanged", () => {
  for (const body of [
    { messages: [user, ours] },
    { messages: [policy, ours, user] },
    { messages: [{ ...ours, content: chat.replace("only", "strictly") }, user] },
    { instructions: "Project override\n" + chat },
    { instructions: chat + " Additional exception." },
    { previous_response_id: "prior", instructions: chat },
    { conversation: "saved", messages: [ours, user] },
    { messages: [{ ...ours, content: [{ type: "image", text: chat }] }, user] },
  ])
    assert.strictEqual(compactPolicy(body), body);
  assert.throws(() => bloodChatPolicy("relative"));
  assert.throws(() => bloodChatPolicy("/tmp/project\nmore"));
});

test("OMP default engineering section is concise and retains the dynamic sections verbatim", () => {
  const prefix = `You are omp's trusted coding assistant.

# Engineering
- Correctness, then maintainability. Delete deadweight; prefer boring, but do not specialize endlessly either.
- Consider performance, NEVER allocate or copy if not needed, do not compute if avoidable.
- Unexpected repo changes are the user's; adapt. User-reported errors, failures, observations are fact, NEVER run checks just to confirm.`;
  const suffix = "\n\n# Personality\nPrivate preference\n\n⁂ Tool Policy\n" + prefix;
  const before = { instructions: prefix + suffix };
  const after = compactPolicy(before);
  assert.ok(after.instructions.length < before.instructions.length);
  assert.ok(after.instructions.endsWith(suffix));
  assert.strictEqual(compactPolicy(after), after);
  const drift = { instructions: prefix.replace("deadweight", "dead code") + suffix };
  assert.strictEqual(compactPolicy(drift), drift);
});

test("guarded tool root stays distinct from OMP session cwd and follows the stable policy", () => {
  const scoped = (path) => compactPolicy({ instructions: bloodChatPolicy(path) }).instructions;
  const first = scoped(root);
  assert.ok(first.endsWith(`Tool paths relative to ${root}. OMP cwd stores session state.`));
  assert.equal(first.slice(0, first.indexOf(root)), scoped("/tmp/new").split("/tmp/new")[0]);
});

test("Blood tools see their project instead of an unrelated OMP state directory", () => {
  const cwd = "/private/tmp/test/state/omp";
  const text = `<system-reminder>\nToday: 2026-12-29; current working directory: '${cwd}'. Do not repeat this information in your reply.\n</system-reminder>\n\n`;
  const reminder = { type: "text", text };
  const task = { type: "text", text: "What is this? " + text };
  const first = { role: "user", content: [reminder, task] };
  const input = { messages: [ours, policy, first, first], tools };
  const snapshot = structuredClone(input);
  const result = compactPolicy(input, cwd);
  assert.equal(
    result.messages[2].content[0].text,
    text.replace(
      "current working directory: '" + cwd + "'",
      () => "tool working directory: '" + root + "'",
    ),
  );
  assert.strictEqual(result.messages[2].content[1], task);
  assert.strictEqual(result.messages[3], first);
  assert.deepEqual(input, snapshot);
  assert.strictEqual(compactPolicy(result, cwd), result);
  for (const dir of [undefined, "/tmp/other/omp", "/tmp/project"]) {
    assert.strictEqual(compactPolicy(input, dir).messages[2], first);
  }
  for (const content of [
    text,
    [reminder],
    [task, reminder],
    [{ ...reminder, text: text + "custom" }, task],
  ]) {
    const item = { role: "user", content };
    assert.strictEqual(compactPolicy({ messages: [ours, item] }, cwd).messages[1], item);
  }
});

test("read/edit only sessions receive executable instructions without changing effort or tool schemas", () => {
  const pair = ["mcp__agent_edit", "mcp__agent_read"].map((name) => ({
    type: "function",
    function: { name },
  }));
  const input = { messages: [ours, user], tools: pair, reasoning_effort: "high", max_tokens: 7280 };
  const changed = compactPolicy(input);
  assert.equal(changed.reasoning_effort, input.reasoning_effort);
  assert.equal(changed.max_tokens, input.max_tokens);
  assert.strictEqual(changed.tools, pair);
  assert.strictEqual(changed.messages[1], user);
  const text = changed.messages[0].content;
  assert.ok(text.includes(root));
  assert.doesNotMatch(text, /code_search|code_grep|Run relevant checks/);
  assert.match(
    text,
    /Read named files directly each turn before editing. Never probe directories with read/,
  );
  assert.match(text, /verified read-back confirms the write, not tests/);
  assert.match(text, /Never bypass refusals/);
  assert.match(text, /Never weaken, skip or delete tests/);
  assert.match(text, /Preserve others' changes/);
  assert.strictEqual(compactPolicy(changed), changed);
  for (const other of [
    [...pair, { type: "function", name: "mcp__agent_bash" }],
    [pair[0], pair[0]],
    [pair[1], { type: "function", name: "edit" }],
  ]) {
    assert.match(
      compactPolicy({ ...input, tools: other }).messages[0].content,
      /Run relevant checks/,
    );
  }
  const override = {
    ...input,
    messages: [{ role: "system", content: "Custom instructions" }, user],
  };
  assert.strictEqual(compactPolicy(override), override);
});
