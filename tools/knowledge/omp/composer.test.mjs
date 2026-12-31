import { test } from "node:test";
import assert from "node:assert/strict";
import { register } from "./composer.js";

test("installed command previews one selected page before any model sees it", async () => {
  let command,
    confirmed = false,
    reads = 0;
  const events = {};
  const ctx = {
    cwd: process.cwd(),
    agent: { kind: "main" },
    hasUI: true,
    model: {
      provider: "sample",
      id: "model",
      api: "openai-completions",
      baseUrl: "https://example.invalid/v1",
    },
    ui: { notify() {}, confirm: async () => confirmed },
  };
  register(
    {
      registerCommand(n, c) {
        assert.equal(n, "knowledge");
        command = c.handler;
      },
      on(n, h) {
        events[n] = h;
      },
    },
    { BLOOD_KNOWLEDGE_URL: "fixture" },
    async () => {
      reads++;
      return Buffer.from("reviewed");
    },
  );
  const ask = () => {
    events.before_agent_start({ reason: "prompt", prompt: "help" });
    return events.before_provider_request(
      { payload: { model: "model", messages: [{ role: "user", content: "help" }] } },
      ctx,
    );
  };
  assert.equal(reads, 0);
  await command("pin /guide/test", ctx);
  assert.equal(ask(), undefined);
  confirmed = true;
  await command("pin /guide/test", ctx);
  assert.match(ask().messages[0].content, /reviewed/);
  assert.equal(ask().messages[1].content, "help");
  events.agent_end();
  assert.equal(ask(), undefined);
  await command("pin /guide/test", ctx);
  await command("unpin", ctx);
  assert.equal(ask(), undefined);
});

test("a confirmed reference stays with the chosen model and first session", async () => {
  let pin;
  const events = {};
  const ctx = {
    cwd: process.cwd(),
    agent: { kind: "main" },
    hasUI: true,
    model: {
      provider: "sample",
      id: "model",
      api: "openai-completions",
      baseUrl: "https://example.invalid/v1",
    },
    ui: { notify() {}, confirm: async () => true },
  };
  register(
    {
      registerCommand(_, c) {
        pin = c.handler;
      },
      on(n, h) {
        events[n] = h;
      },
    },
    { BLOOD_KNOWLEDGE_URL: "fixture" },
    async () => Buffer.from("reviewed"),
  );
  await pin("pin /guide/example", ctx);
  events.before_agent_start({ reason: "prompt", prompt: "code" });
  const event = { payload: { model: "model", messages: [{ role: "user", content: "code" }] } };
  const send = events.before_provider_request;
  assert.equal(
    send(event, { ...ctx, model: { ...ctx.model, baseUrl: "https://other.invalid" } }),
    undefined,
  );
  assert.equal(send(event, { ...ctx, agent: { kind: "subagent" } }), undefined);
  assert.equal(
    send(
      {
        payload: {
          ...event.payload,
          messages: [...event.payload.messages, ...event.payload.messages],
        },
      },
      ctx,
    ),
    undefined,
  );
  assert.equal(send(event, ctx).messages.length, 2);
  events.session_switch();
  events.before_agent_start({ reason: "prompt", prompt: "code" });
  assert.equal(send(event, ctx), undefined);
});
