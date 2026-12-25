// `--mode rpc` and `rpc-ui`, driven by a client written from omp's rpc.md.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { lab } from "./chat-bench.mjs";
import { rpc } from "./rpc-client.mjs";

const types = (c, from = 0) => c.frames.slice(from).map((f) => f.type);
const hold = () => {
  let release;
  const gate = new Promise((done) => (release = done));
  return { release, meanwhile: () => gate };
};

test("ready, a prompt with a tool, and what is kept of it", async (t) => {
  const l = await lab(t, [
    { say: "Looking. ", calls: [["read", { path: "greet.txt" }]] },
    { think: "hm", say: "It says hello." },
  ]);
  const c = rpc(t, l);
  const ready = await c.wait((f) => f.type === "ready");
  assert.equal(c.frames[0], ready);
  assert.deepEqual(ready.supportedProtocolVersions, [1, 2]);
  assert.equal(ready.maxFrameBytes, 1048576);
  const commands = await c.wait((f) => f.type === "available_commands_update");
  assert.ok(commands.commands.some((x) => x.name === "compact"));
  const done = await c.prompt("what does greet.txt say?");
  assert.equal(done.status, "completed");
  assert.equal(done.agentInvoked, true);
  assert.equal(done.sessionSettled, true);
  await c.wait((f) => f.type === "session_settled");
  const seen = types(c).join(" ");
  for (const word of [
    "response agent_start turn_start message_start message_end message_start message_update",
    "tool_execution_start tool_execution_end message_start message_end turn_end turn_start",
    "message_end turn_end agent_end prompt_result session_settled",
  ])
    assert.ok(seen.includes(word), `${word}\n${seen}`);
  const deltas = c.frames.filter((f) => f.assistantMessageEvent?.type === "text_delta");
  assert.equal(
    deltas.map((f) => f.assistantMessageEvent.delta).join(""),
    "Looking. It says hello.",
  );
  assert.ok(c.frames.some((f) => f.assistantMessageEvent?.type === "thinking_delta"));
  const tool = c.frames.find((f) => f.type === "tool_execution_start");
  assert.equal(tool.toolName, "read");
  assert.deepEqual(tool.args, { path: "greet.txt" });
  const state = await c.data("get_state");
  assert.equal(state.model.id, "m");
  assert.equal(state.messageCount, 2);
  assert.equal(state.isStreaming, false);
  assert.equal(state.isSettled, true);
  const { messages } = await c.data("get_messages");
  assert.deepEqual(
    messages.map((m) => m.role),
    ["user", "assistant", "toolResult", "assistant"],
  );
  assert.equal((await c.data("get_last_assistant_text")).text, "It says hello.");
  const { entries, leafId } = await c.data("get_entries");
  assert.equal(entries.length, 4);
  assert.equal(leafId, entries[3].id);
  const since = await c.data("get_entries", { since: entries[1].id });
  assert.equal(since.entries.length, 2);
  const unknown = await c.call("get_entries", { since: "nope" });
  assert.equal(unknown.code, "unknown_since");
  const { tree } = await c.data("get_tree");
  assert.equal(tree[0].children[0].entry.id, entries[1].id);
  await c.data("set_label", { entryId: entries[0].id, label: "start" });
  assert.equal((await c.data("get_tree")).tree[0].label, "start");
  const page = await c.data("get_messages_page", { limit: 3 });
  assert.equal(page.totalMessages, 4);
  const rest = await c.data("get_messages_page", { limit: 3, cursor: page.nextCursor });
  assert.equal(rest.messages.length, 1);
  assert.equal(rest.nextCursor, undefined);
  const stats = await c.data("get_session_stats");
  assert.equal(stats.userMessages, 1);
  assert.equal(stats.sessionId, state.sessionId);
  assert.equal(await c.close(), 0, c.errors());
});

test("bad lines, unknown commands, and settings of the session", async (t) => {
  const l = await lab(t, []);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  c.send("{not json");
  const parse = await c.wait((f) => f.command === "parse");
  assert.equal(parse.success, false);
  assert.equal(parse.id, undefined);
  const no = await c.call("no_such_thing");
  assert.equal(no.success, false);
  assert.equal(no.command, "no_such_thing");
  await c.data("set_steering_mode", { mode: "all" });
  await c.data("set_follow_up_mode", { mode: "all" });
  await c.data("set_interrupt_mode", { mode: "wait" });
  let state = await c.data("get_state");
  assert.deepEqual(
    [state.steeringMode, state.followUpMode, state.interruptMode],
    ["all", "all", "wait"],
  );
  assert.equal((await c.call("set_steering_mode", { mode: "x" })).success, false);
  const { models } = await c.data("get_available_models");
  assert.ok(models.some((m) => m.id === "m-large"));
  const missing = await c.call("set_model", { provider: "custom", modelId: "nope" });
  assert.equal(missing.error, "Model not found: custom/nope");
  assert.equal(
    (await c.data("set_model", { provider: "custom", modelId: "m-large" })).id,
    "m-large",
  );
  assert.equal((await c.data("cycle_model")).model.id, "m");
  const picked = await c.data("get_model_picker", { query: "large" });
  assert.equal(picked.total, 1);
  await c.data("set_thinking_level", { level: "high" });
  assert.equal((await c.data("get_state")).thinkingLevel, "high");
  assert.equal((await c.data("cycle_thinking_level")).level, "xhigh");
  assert.equal((await c.data("get_available_thinking_levels")).levels[0], "off");
  await c.data("set_session_name", { name: "a thread" });
  assert.equal((await c.data("get_state")).sessionName, "a thread");
  assert.equal(
    (await c.call("set_session_name", { name: " " })).error,
    "Session name cannot be empty",
  );
  const phases = [{ name: "Look", tasks: [{ content: "read it", status: "in_progress" }] }];
  assert.deepEqual((await c.data("set_todos", { phases })).todoPhases, phases);
  assert.deepEqual((await c.data("get_state")).todoPhases, phases);
  assert.equal((await c.data("predict_word", { text: "hel", cursor: 3 })).suffix, null);
  assert.deepEqual(await c.data("set_ask_dialog", { enabled: true }), { enabled: true });
  const signers = (await c.data("get_login_providers")).providers.map((p) => p.id);
  assert.ok(signers.includes("claude") && signers.includes("openrouter"), signers);
  assert.equal((await c.call("login", { providerId: "deepseek" })).success, false);
  assert.deepEqual(await c.data("set_cache_warming", { mode: "off" }), { mode: "off" });
  await c.data("set_auto_compaction", { enabled: false });
  state = await c.data("get_state");
  assert.equal(state.autoCompactionEnabled, false);
  assert.equal(await c.close(), 0, c.errors());
});

test("the queue: steer, follow up, take back and promote", async (t) => {
  const first = hold();
  const l = await lab(t, [
    { ...first, calls: [["read", { path: "greet.txt" }]] },
    { say: "one" },
    { say: "two" },
  ]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  const run = await c.call("prompt", { message: "start" });
  assert.equal(run.success, true);
  const busy = await c.call("prompt", { message: "no behaviour" });
  assert.equal(busy.success, false);
  await c.data("steer", { message: "drop me" });
  await c.data("steer", { message: "use this" });
  const later = await c.call("prompt", { message: "then that", streamingBehavior: "followUp" });
  assert.equal(later.success, true);
  await c.data("follow_up", { message: "and me" });
  let state = await c.data("get_state");
  assert.equal(state.isStreaming, true);
  assert.deepEqual(state.queuedMessages, {
    steering: ["drop me", "use this"],
    followUp: ["then that", "and me"],
  });
  assert.equal(
    (await c.data("remove_queued_message", { message: "drop me", queue: "steering" })).removed,
    true,
  );
  assert.equal(
    (await c.data("remove_queued_message", { message: "drop me", queue: "steering" })).removed,
    false,
  );
  assert.equal((await c.data("promote_queued_message", { message: "and me" })).promoted, true);
  state = await c.data("get_state");
  assert.deepEqual(state.queuedMessages.followUp, ["then that"]);
  first.release();
  const second = await c.wait((f) => f.type === "prompt_result" && f.id === later.id);
  assert.equal(second.status, "completed");
  await c.wait((f) => f.type === "session_settled");
  const sent = l.asked.map((a) => JSON.stringify(a.body.messages));
  assert.ok(sent[1].includes("use this"), sent[1]);
  assert.ok(!sent.join("").includes("drop me"));
  assert.ok(sent.at(-1).includes("then that"));
  assert.ok(c.frames.some((f) => f.type === "queue_update" && f.followUp.length === 2));
  assert.equal(await c.close(), 0, c.errors());
});

test("abort, and the queue given back", async (t) => {
  const first = hold();
  const l = await lab(t, [{ ...first, say: "late" }, { say: "again" }]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  const run = await c.call("prompt", { message: "start" });
  await c.data("follow_up", { message: "after it" });
  const back = await c.data("abort_and_restore_queue");
  assert.deepEqual(back, { steering: [], followUp: [{ text: "after it" }] });
  const result = await c.wait((f) => f.type === "prompt_result" && f.id === run.id);
  assert.equal(result.status, "aborted");
  first.release();
  await c.wait((f) => f.type === "session_settled");
  assert.equal((await c.data("get_state")).queuedMessageCount, 0);
  const next = await c.call("abort_and_prompt", { message: "instead" });
  assert.equal(next.success, true);
  const done = await c.wait((f) => f.type === "prompt_result" && f.id === next.id);
  assert.equal(done.status, "completed");
  assert.equal(await c.close(), 0, c.errors());
});

test("a slash command that asks no model, and one that does", async (t) => {
  const l = await lab(t, [{ say: "yes" }, { say: "aside" }]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  const local = await c.data("prompt", { message: "/think low" });
  assert.deepEqual(local, { agentInvoked: false });
  assert.ok(c.frames.some((f) => f.type === "command_output" && f.text.includes("low")));
  assert.equal(l.asked.length, 0);
  await c.prompt("hello");
  const again = await c.prompt("/retry");
  assert.equal(again.status, "completed");
  assert.equal(await c.close(), 0, c.errors());
});

test("approval is asked of the host, and refused when there is none", async (t) => {
  const write = { calls: [["write", { path: "made.txt", content: "x\n" }]] };
  const l = await lab(t, [write, { say: "made" }, write, { say: "not made" }]);
  const c = rpc(t, l, ["--approval-mode", "always-ask"]);
  await c.wait((f) => f.type === "ready");
  const run = await c.call("prompt", { message: "make it" });
  const ask = await c.wait((f) => f.type === "extension_ui_request");
  assert.equal(ask.method, "select");
  assert.equal(ask.approval, true);
  assert.ok(!existsSync(join(l.src, "made.txt")));
  c.send({ type: "extension_ui_response", id: ask.id, value: "Yes" });
  await c.wait((f) => f.type === "prompt_result" && f.id === run.id);
  assert.equal(readFileSync(join(l.src, "made.txt"), "utf8"), "x\n");
  assert.equal(await c.close(), 0, c.errors());
  const headless = rpc(t, l, ["--approval-mode", "always-ask", "--no-ui"]);
  await headless.wait((f) => f.type === "ready");
  await headless.prompt("make it");
  assert.ok(!headless.frames.some((f) => f.type === "extension_ui_request"));
  assert.ok(JSON.stringify(l.asked.at(-1).body).includes("Failed"));
  assert.equal(await headless.close(), 0, headless.errors());
});

test("tools and URLs of the host", async (t) => {
  const l = await lab(t, [
    { calls: [["echo_host", { message: "hi" }]] },
    { calls: [["read", { path: "db://users/42" }]] },
    { calls: [["write", { path: "db://users/42", content: "new" }]] },
    { say: "done" },
  ]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  const tools = [
    {
      name: "echo_host",
      description: "Echo",
      parameters: { type: "object", properties: { message: { type: "string" } } },
    },
  ];
  assert.deepEqual(await c.data("set_host_tools", { tools }), { toolNames: ["echo_host"] });
  assert.equal(
    (await c.call("set_host_uri_schemes", { schemes: [{ scheme: "skill" }] })).success,
    false,
  );
  const schemes = [{ scheme: "DB", writable: true }];
  assert.deepEqual(await c.data("set_host_uri_schemes", { schemes }), { schemes: ["db"] });
  const run = await c.call("prompt", { message: "go" });
  const call = await c.wait((f) => f.type === "host_tool_call");
  assert.equal(call.toolName, "echo_host");
  assert.deepEqual(call.arguments, { message: "hi" });
  c.send({
    type: "host_tool_result",
    id: call.id,
    result: { content: [{ type: "text", text: "echoed hi" }] },
  });
  const get = await c.wait((f) => f.type === "host_uri_request");
  assert.deepEqual([get.operation, get.url], ["read", "db://users/42"]);
  c.send({ type: "host_uri_result", id: get.id, content: "name=Alice" });
  const put = await c.wait((f) => f.type === "host_uri_request" && f.id !== get.id);
  assert.deepEqual([put.operation, put.content], ["write", "new"]);
  c.send({ type: "host_uri_result", id: put.id, isError: true, error: "row is locked" });
  await c.wait((f) => f.type === "prompt_result" && f.id === run.id);
  const told = JSON.stringify(l.asked.at(-1).body.messages);
  for (const word of ["echoed hi", "name=Alice", "row is locked"])
    assert.ok(told.includes(word), word);
  assert.equal(await c.close(), 0, c.errors());
});

test("other chats: a new one, back to the old, fork and branch", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }, { say: "three" }]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  await c.prompt("first");
  await c.prompt("second");
  const old = (await c.data("get_state")).sessionId;
  assert.deepEqual(await c.data("new_session"), { cancelled: false });
  const fresh = await c.data("get_state");
  assert.notEqual(fresh.sessionId, old);
  assert.equal(fresh.messageCount, 0);
  await c.data("switch_session", { sessionId: old });
  assert.equal((await c.data("get_state")).messageCount, 4);
  assert.equal(
    (await c.call("switch_session", { sessionId: "nope" })).error,
    'Session "nope" not found',
  );
  const { messages } = await c.data("get_branch_messages");
  assert.deepEqual(
    messages.map((m) => m.text),
    ["first", "second"],
  );
  assert.deepEqual(await c.data("fork"), { cancelled: false });
  const copy = await c.data("get_state");
  assert.notEqual(copy.sessionId, old);
  assert.equal(copy.messageCount, 4);
  const cut = await c.data("branch", { entryId: messages[1].entryId });
  assert.deepEqual(cut, { cancelled: false, text: "second" });
  assert.equal((await c.data("get_state")).messageCount, 2);
  const uuid = "0f8fad5b-d9cb-469f-a165-70867728950e";
  await c.data("new_session", { sessionId: uuid });
  assert.equal((await c.data("get_state")).sessionId, uuid);
  await c.data("clear_context");
  assert.equal(await c.close(), 0, c.errors());
});

test("a thread's own folder is opened again", async (t) => {
  const l = await lab(t, [{ say: "one" }]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  const sessionDir = join(l.root, "thread");
  const opened = await c.data("open_session", { sessionDir });
  assert.equal(opened.resumed, false);
  await c.prompt("remember");
  await c.data("new_session");
  const again = await c.data("open_session", { sessionDir });
  assert.equal(again.resumed, true);
  assert.equal(await c.close(), 0, c.errors());
});

test("bash, a side question, compaction, export and a large frame in pieces", async (t) => {
  const l = await lab(t, [{ say: "hi" }, { say: "beside" }, { say: "summed" }]);
  const c = rpc(t, l, ["--network", "none"]);
  await c.wait((f) => f.type === "ready");
  await c.prompt("hello");
  const ran = await c.data("bash", { command: "echo out; exit 3", excludeFromContext: true });
  assert.deepEqual([ran.output, ran.exitCode, ran.cancelled], ["out\n", 3, false]);
  const { record } = await c.data("btw", { question: "why?" });
  assert.equal(record.status, "running");
  const full = await c.wait((f) => f.type === "btw_record" && f.record.status !== "running");
  assert.equal(full.record.answer, "beside");
  assert.equal((await c.data("get_btw_history")).records.length, 1);
  assert.equal((await c.data("btw_cancel")).cancelled, false);
  const summed = await c.data("compact");
  assert.ok(summed);
  assert.ok(types(c).includes("manual_compaction_end"));
  const { path } = await c.data("export_html", { outputPath: "out.html" });
  assert.equal(path, "out.html");
  assert.ok(existsSync(join(l.src, "out.html")));
  assert.deepEqual(await c.data("set_subagent_subscription", { level: "progress" }), {
    level: "progress",
  });
  assert.deepEqual(await c.data("get_subagents"), { subagents: [] });
  assert.deepEqual(await c.data("cancel_subagent", { subagentId: "x" }), { cancelled: false });
  const kept = await c.data("set_event_filter", { events: ["agent_end"], messageUpdates: "delta" });
  assert.deepEqual(kept, { events: ["agent_end"], messageUpdates: "delta" });
  const from = c.frames.length;
  await c.prompt("again");
  assert.ok(!types(c, from).includes("message_update"));
  assert.ok(types(c, from).includes("agent_end"));
  await c.data("negotiate_protocol", { protocolVersion: 2 });
  await c.data("bash", {
    command: "head -c 700000 /dev/zero | tr '\\0' a",
    excludeFromContext: true,
  });
  assert.equal(await c.close(), 0, c.errors());
});

test("subagents are told of, listed, spoken to and read", async (t) => {
  const helper = hold();
  const step = (body) => {
    const words = JSON.stringify(body.messages);
    const rounds = body.messages.filter((m) => m.role === "assistant").length;
    if (body.messages[1].content.startsWith("go"))
      return rounds === 0
        ? {
            calls: [
              [
                "task",
                { context: "Count.", tasks: [{ name: "Look", agent: "scout", task: "two" }] },
              ],
            ],
          }
        : rounds === 1
          ? { calls: [["wait", {}]] }
          : { say: "All done." };
    return words.includes("also this")
      ? { say: "found it, and this" }
      : { say: "found it", meanwhile: helper.meanwhile };
  };
  const l = await lab(t, Array(12).fill(step));
  const c = rpc(t, l, ["--helpers", "2"]);
  await c.wait((f) => f.type === "ready");
  await c.data("set_subagent_subscription", { level: "progress" });
  const run = await c.call("prompt", { message: "go" });
  const seen = (status) => (f) =>
    f.type === "subagent_lifecycle" && f.payload.id === "Look" && f.payload.status === status;
  await c.wait(seen("started"));
  const { subagents } = await c.data("get_subagents");
  assert.deepEqual(
    subagents.map((h) => [h.id, h.status]),
    [["Look", "running"]],
  );
  await c.data("steer_subagent", { subagentId: "Look", message: "also this" });
  helper.release();
  await c.wait(seen("completed"));
  await c.wait((f) => f.type === "prompt_result" && f.id === run.id);
  const read = await c.data("get_subagent_messages", { subagentId: "Look" });
  assert.ok(JSON.stringify(read.messages).includes("found it"), JSON.stringify(read));
  assert.ok(read.nextByte > read.fromByte);
  assert.deepEqual(await c.data("cancel_subagent", { subagentId: "Look" }), { cancelled: false });
  assert.equal(await c.close(), 0, c.errors());
});

test("a sign-in opens its link through the host", async (t) => {
  const l = await lab(t, []);
  const bin = join(l.root, "bin");
  mkdirSync(bin);
  writeFileSync(
    join(bin, "claude"),
    "#!/bin/sh\necho 'Open https://example.test/login?code=1 to sign in'\n",
    { mode: 0o755 },
  );
  l.env.CLAUDE_BIN = join(bin, "claude");
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  await c.data("login", { providerId: "claude" });
  const open = c.frames.find((f) => f.method === "open_url");
  assert.equal(open.url, "https://example.test/login?code=1");
  assert.equal(open.type, "extension_ui_request");
  assert.equal(await c.close(), 0, c.errors());
});

test("a helper can be seen and stopped", async (t) => {
  const l = await lab(t, []);
  mkdirSync(join(l.src, "x"), { recursive: true });
  writeFileSync(join(l.src, "x", "y"), "");
  const c = rpc(t, l, [], "rpc-ui");
  await c.wait((f) => f.type === "ready");
  assert.equal((await c.call("steer_subagent", { subagentId: "a", message: "hi" })).success, false);
  assert.equal((await c.call("get_subagent_messages", { subagentId: "a" })).success, false);
  assert.equal(await c.close(), 0, c.errors());
});

test("the queue can be delivered at once, and a run resumed", async (t) => {
  const first = hold();
  const l = await lab(t, [{ ...first, say: "late" }, { say: "delivered" }, { say: "resumed" }]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  assert.equal((await c.call("resume")).error, "Nothing to resume");
  assert.deepEqual(await c.data("abort_and_deliver_queue"), { aborted: false });
  await c.call("prompt", { message: "start" });
  await c.data("follow_up", { message: "now this" });
  assert.deepEqual(await c.data("abort_and_deliver_queue"), { aborted: true });
  first.release();
  await c.wait((f) => f.type === "session_settled");
  assert.ok(JSON.stringify(l.asked.at(-1).body.messages).includes("now this"));
  const from = c.frames.length;
  await c.data("resume");
  await c.wait((f) => f.type === "session_settled", from);
  assert.ok(JSON.stringify(l.asked.at(-1).body.messages.at(-1)).includes("Continue."));
  assert.equal(await c.close(), 0, c.errors());
});

test("goals, handoff, the lease, sign-out and the rest", async (t) => {
  const l = await lab(t, [{ say: "working on it" }, { say: "noted" }, { say: "the handoff" }]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  assert.deepEqual(await c.data("goal", { op: "get" }), { goal: null, state: null });
  assert.equal(
    (await c.call("goal", { op: "create", objective: "x", token_budget: 0 })).success,
    false,
  );
  assert.equal((await c.call("goal", { op: "pause" })).success, false);
  await c.data("set_auto_retry", { enabled: false });
  await c.data("abort_retry");
  await c.data("abort_bash");
  await c.data("abort_branch_summary");
  await c.data("predict_word_feedback", { accepted: false });
  assert.deepEqual(await c.data("btw_cancel"), { cancelled: false });
  await c.prompt("hello");
  const { sessionId } = await c.data("get_state");
  const lease = await c.data("get_session_lease", { sessionIds: [sessionId, "none"] });
  assert.deepEqual(lease, { held: [sessionId], unknown: [] });
  const local = await c.data("handoff", { local: true });
  assert.ok(existsSync(local.savedPath), JSON.stringify(local));
  const { entries } = await c.data("get_entries");
  const moved = await c.data("navigate_tree", { entryId: entries[0].id });
  assert.equal(moved.editorText, "hello");
  const { accounts } = await c.data("get_logout_accounts", { providerId: "deepseek" });
  assert.equal(accounts[0].type, "api_key");
  assert.equal(await c.close(), 0, c.errors());
});

test("a goal has omp's token budget, and is paused and resumed", async (t) => {
  const work = { calls: [["bash", { command: "true" }]] };
  const l = await lab(t, [{ say: "a start" }, work, { say: "GOAL REACHED" }]);
  // omp works on toward a goal without being asked only in its own chat, unless told so.
  const always = { continuation_modes: ["interactive", "rpc"] };
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify({ goal: always }));
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  await c.data("goal", { op: "create", objective: "tidy up", token_budget: 1 });
  const until = async (want) => {
    for (let k = 0; k < 100; k += 1) {
      const { goal } = await c.data("goal", { op: "get" });
      if (want(goal)) return goal;
      await new Promise((r) => setTimeout(r, 100));
    }
    assert.fail("the goal did not come to it");
  };
  const goal = await until((g) => g?.status === "paused");
  assert.equal(goal.status, "paused", JSON.stringify(goal));
  assert.equal(goal.tokenBudget, 1);
  assert.ok(goal.tokensUsed >= 1, JSON.stringify(goal));
  // Spent, so not asked again; and it cannot go on without a larger one.
  assert.equal(l.asked.length, 1);
  // A command that starts no run has no `prompt_result`.
  await c.data("prompt", { message: "/goal budget off" });
  await c.data("goal", { op: "pause" });
  assert.equal((await c.data("get_state")).goal.status, "paused");
  await c.data("goal", { op: "resume" });
  await until((g) => g === null);
  assert.equal(l.asked.length, 3);
  assert.equal(await c.close(), 0, c.errors());
});

test("a goal's budget holds where nothing goes on by itself", async (t) => {
  const l = await lab(t, [{ say: "a start" }, { say: "never asked" }]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  await c.data("goal", { op: "create", objective: "tidy up", token_budget: 1 });
  let goal;
  for (let k = 0; k < 100 && goal?.status !== "paused"; k += 1) {
    await new Promise((r) => setTimeout(r, 100));
    ({ goal } = await c.data("goal", { op: "get" }));
  }
  assert.equal(goal.status, "paused");
  assert.equal(l.asked.length, 1);
  assert.equal(await c.close(), 0, c.errors());
});

test("navigate_tree sums up the branch left behind, and the summary can be stopped", async (t) => {
  const l = await lab(t, [
    { say: "one" },
    { say: "two" },
    { say: "half a sum", cut: true, hang: true },
    { say: "WHAT WAS LEFT" },
    { say: "three" },
  ]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  await c.prompt("first");
  await c.prompt("second");
  const { entries } = await c.data("get_entries");
  const to = { entryId: entries[2].id, summarize: true, customInstructions: "the files" };
  const stopped = c.data("navigate_tree", to);
  while (l.asked.length < 3) await new Promise((r) => setTimeout(r, 20));
  await c.data("abort_branch_summary");
  assert.deepEqual(await stopped, { cancelled: true, aborted: true });
  assert.equal((await c.data("get_state")).messageCount, 4);
  const moved = await c.data("navigate_tree", to);
  assert.equal(moved.editorText, "second");
  assert.match(JSON.stringify(l.asked[3].body.messages), /the files/u);
  await c.prompt("third");
  assert.match(JSON.stringify(l.asked[4].body.messages), /WHAT WAS LEFT/u);
  assert.equal(await c.close(), 0, c.errors());
});

test("a value of the wrong kind is refused, not read as false", async (t) => {
  const l = await lab(t, []);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  const names = (await c.data("get_available_commands")).commands.map((x) => x.name);
  assert.ok(names.includes("compact"));
  await c.data("set_fast_mode", { enabled: true });
  assert.equal(
    (await c.call("set_fast_mode", { enabled: "yes" })).error,
    "set_fast_mode requires boolean enabled",
  );
  assert.equal((await c.call("set_slow_mode", {})).error, "set_slow_mode requires boolean enabled");
  assert.equal((await c.data("get_state")).fastModeEnabled, true);
  for (const [type, args, name] of [
    ["set_auto_retry", { enabled: "x" }, "enabled"],
    ["set_auto_compaction", { enabled: 1 }, "enabled"],
    ["set_ask_dialog", {}, "enabled"],
    ["get_model_picker", { limit: "3" }, "limit"],
    ["goal", { op: "create", objective: "x", token_budget: "9" }, "token_budget"],
    ["navigate_tree", { entryId: "x", summarize: "no" }, "summarize"],
  ]) {
    const got = await c.call(type, args);
    assert.equal(got.success, false, type);
    assert.match(got.error, new RegExp(name), type);
  }
  await c.data("set_slow_mode", { enabled: false });
  await c.data("abort");
  const out = await c.call("logout", { providerId: "nowhere" });
  assert.equal(out.success, false);
  assert.match(out.error, /there is no provider nowhere/);
});
