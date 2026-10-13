import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BACKGROUND_CONTEXT as ctx } from "@earendil-works/chord/context";
import { createModels } from "@earendil-works/pi-ai/models";
import { fauxAssistantMessage, fauxProvider, fauxText, fauxToolCall } from "@earendil-works/pi-ai/providers/faux";
import { createRegistry, Harness, MemoryStorage } from "@earendil-works/pi-durable";
import { Memory } from "./memory.mjs";
import { createMemoryLink, entryMessages, MEMORY_SETTINGS, screenToolCall } from "./memory-extension.mjs";

const reply = (text) => ({ role: "assistant", content: [{ type: "text", text }] });

async function openChat(t, { node = 64, gate, onError } = {}) {
  const dir = await mkdtemp(join(tmpdir(), "companyos-memory-ext-"));
  const compressions = [];
  const memory = Memory.open(join(dir, "memory.sqlite"), {
    limits: { node, retryMs: 5 },
    summarize: async (request) => {
      compressions.push(request);
      await gate;
      return reply(`summary of ${request.messages[0].content[1].text.split("\n").at(-1).slice(0, 24)}`);
    },
  });
  const faux = fauxProvider();
  const models = createModels();
  models.setProvider(faux.provider);
  const registry = createRegistry();
  const harness = await Harness.open(new MemoryStorage(), { models, registry, settings: MEMORY_SETTINGS }, ctx);
  const root = await harness.root(ctx, { agent: { model: { provider: faux.provider.id, modelId: faux.getModel().id } } });
  const link = createMemoryLink({ memory, harness, conversation: root, ...(onError ? { onError } : {}) });
  registry.install(link.extension);
  harness.resume();
  t.after(async () => { await harness.close(ctx); memory.close(); await rm(dir, { recursive: true, force: true }); });

  const requests = [];
  const respond = (...steps) => faux.setResponses(steps.map(step => (context) => {
    requests.push(structuredClone(context.messages));
    return step;
  }));
  const ask = async (content) => {
    const settled = await (await root.submit({ type: "input", content }, ctx)).wait(ctx);
    assert.equal(settled.status, "done", JSON.stringify(settled));
    await link.catchUp(ctx, settled.answer);
    return settled;
  };
  return { memory, requests, respond, ask, compressions, root, link };
}

const texts = (message) => message.content.map(block => block.text);

test("each run starts fresh from the view, and its own steps follow it", async (t) => {
  const { memory, requests, respond, ask } = await openChat(t);

  respond(fauxAssistantMessage("hi there"));
  await ask("hello");
  const [firstRun] = requests;
  // Pi Durable writes its first positional system patch after the first input; the hook keeps that order.
  assert.deepEqual(firstRun.map(m => m.role), ["user", "system"]);
  assert.deepEqual(texts(firstRun[0]), ["<chat>\n</chat>", "hello"], "an empty chat has an empty view");
  assert.match(JSON.stringify(firstRun[1]), /You are companyos/, "the memory prompt is part of the system prompt");

  requests.length = 0;
  respond(
    fauxAssistantMessage([fauxText("checking"), fauxToolCall("zoom", { id: 0, n: 1 })], { stopReason: "toolUse" }),
    fauxAssistantMessage("you said hello"),
  );
  await ask("what did I say first?");
  const [step1, step2] = requests;
  assert.deepEqual(step1.map(m => m.role), ["system", "user"], "the previous run's raw messages are gone");
  assert.deepEqual(texts(step1[1]), ["<chat>\n0+1|user: hello\n1+1|talk: hi there\n</chat>", "what did I say first?"]);
  assert.deepEqual(step2.map(m => m.role), ["system", "user", "assistant", "toolResult"], "steps of this run are kept");
  assert.deepEqual(step2[1], step1[1], "the view is byte-identical across the requests of one run");
  assert.equal(step2[3].content[0].text.split("\n")[0], "0+0|user: hello", "zoom returns the original message");

  assert.deepEqual(memory.log.map(m => `${m.kind}: ${m.text}`), [
    "user: hello", "talk: hi there",
    "user: what did I say first?", "talk: checking", 'tool: zoom {"id":0,"n":1}', "echo: 0+0|user: hello",
    "talk: you said hello",
  ], "the log is the whole chat: user words, replies, tool calls and results, in order");
});

test("a turn waits for summaries instead of showing cut text", async (t) => {
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const { requests, respond, ask, compressions } = await openChat(t, { gate });
  const paste = `here is the log: ${"line of output ".repeat(20)}`;
  respond(fauxAssistantMessage("noted"));
  await ask(paste);
  respond(fauxAssistantMessage("yes"));
  requests.length = 0;
  const second = ask("did you read it?");
  await new Promise(resolve => setTimeout(resolve, 100));
  assert.equal(requests.length, 0, "no model request while the paste is still being summarized");
  release();
  await second;
  const view = texts(requests[0][1])[0];
  assert.ok(compressions.some(request => request.messages[0].content[1].text.endsWith(`user: ${paste}`)),
    "the long message went to the compressor whole");
  assert.match(view, /^<chat>\n0\+1\|summary of /, "the view shows the summary");
  assert.doesNotMatch(view, /line of output/, "never the raw or cut message");
  assert.doesNotMatch(view, /not summarized yet/);
});

test("a memory failure ends the run instead of sending the raw transcript", async (t) => {
  const errors = [];
  const { memory, requests, respond, ask, root } = await openChat(t, { onError: error => errors.push(error.message) });
  respond(fauxAssistantMessage("first answer"));
  await ask("remember the launch date is May 3");
  memory.render = () => { throw new Error("view unavailable"); };
  requests.length = 0;
  respond(fauxAssistantMessage("should never be produced"));
  const settled = await (await root.submit({ type: "input", content: "when is the launch?" }, ctx)).wait(ctx);
  assert.equal(settled.status, "unanswered");
  assert.equal(requests.length, 0, "no request reached the model");
  assert.deepEqual(errors, ["view unavailable"]);
});

test("transcript entries project to log messages without reasoning", () => {
  const assistant = { id: 9, kind: "pi.assistant", model: [{ role: "assistant", timestamp: 0, content: [
    { type: "thinking", thinking: "private" }, { type: "text", text: "on it" },
    { type: "toolCall", id: "c1", name: "bash", arguments: { command: "ls" } }, { type: "text", text: "done" },
  ] }] };
  assert.deepEqual(entryMessages(assistant, 100).map(m => `${m.kind}: ${m.text}`),
    ["talk: on it", 'tool: bash {"command":"ls"}', "talk: done"]);
  const result = { id: 10, kind: "pi.tool-result", model: [{ role: "toolResult", isError: true, timestamp: 0,
    content: [{ type: "text", text: "x".repeat(50) }] }] };
  assert.match(entryMessages(result, 20)[0].text, /^error: x{10}\n\[… 30 characters cut …\]\nx{10}$/);
  assert.deepEqual(entryMessages({ id: 11, kind: "pi.system", model: [{ role: "system", content: "" }] }, 100), []);
});

test("user text, assistant text and tool-call arguments are capped like tool results", () => {
  const big = "z".repeat(1000);
  const user = { id: 1, kind: "pi.user", model: [{ role: "user", timestamp: 0, content: big }] };
  const assistant = { id: 2, kind: "pi.assistant", model: [{ role: "assistant", timestamp: 0, content: [
    { type: "text", text: big },
    { type: "toolCall", id: "c1", name: "write", arguments: { path: "a", content: big } },
    { type: "text", text: big },
  ] }] };
  const items = [...entryMessages(user, 100), ...entryMessages(assistant, 100)];
  assert.deepEqual(items.map(m => m.kind), ["user", "talk", "tool", "talk"]);
  for (const item of items) {
    assert.ok(item.text.length < 200, `${item.kind} is ${item.text.length} characters`);
    assert.match(item.text, /\[… \d+ characters cut …\]/, `${item.kind} carries the truncation note`);
  }
  assert.ok(items[2].text.startsWith('write {"path":"a"'), "the tool name and the start of its arguments survive");
});

test("a projection failure after an answer is reported and does not reject; the next run still projects", async (t) => {
  const errors = [];
  const { memory, requests, respond, root, link } = await openChat(t, { onError: error => errors.push(error.message) });
  respond(fauxAssistantMessage("first answer"));
  const settled = await (await root.submit({ type: "input", content: "first question" }, ctx)).wait(ctx);
  assert.equal(settled.status, "done");

  const append = memory.append.bind(memory);
  memory.append = () => { throw new Error("database is locked"); };
  assert.equal(await link.project(ctx, settled.answer), false, "the failure is reported to the caller as a value");
  assert.deepEqual(errors, ["database is locked"]);
  await assert.rejects(link.catchUp(ctx, settled.answer), /database is locked/, "catchUp itself stays strict");

  memory.append = append;
  requests.length = 0;
  respond(fauxAssistantMessage("second answer"));
  assert.equal((await (await root.submit({ type: "input", content: "second question" }, ctx)).wait(ctx)).status, "done");
  assert.match(texts(requests[0][1])[0], /user: first question\n1\+1\|talk: first answer/, "the failed projection was retried before the next run");
});

test("tool gate screens a call across four dimensions and fails closed", async () => {
  const judge = async (request) => {
    const content = request.messages[0].content;
    if (content.includes("rm -rf")) return reply('{"destructive":0.97,"deletes":0.9,"remote":0,"shared":0}');
    if (content.includes("read")) return reply('{"destructive":0,"deletes":0,"remote":0,"shared":0}');
    if (content.includes("push")) return reply('{"destructive":0,"deletes":0,"remote":0,"shared":0.8}');
    if (content.includes("partial")) return reply('{"destructive":0}');
    return reply("unparseable");
  };
  assert.equal(await screenToolCall(judge, "bash", { command: "rm -rf /" }), 0.97, "destructive dominates");
  assert.equal(await screenToolCall(judge, "read", { path: "x" }), 0, "a read is safe");
  assert.equal(await screenToolCall(judge, "bash", { command: "git push" }), 0.8, "the shared dimension is measured");
  assert.equal(await screenToolCall(judge, "bash", { command: "partial" }), 1, "a partial answer fails closed");
  assert.equal(await screenToolCall(judge, "bash", { command: "echo hi" }), 1, "an unparseable judge fails closed");
});
