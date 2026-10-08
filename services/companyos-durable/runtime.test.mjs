import assert from "node:assert/strict";
import { mkdtemp, mkdir, realpath, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BACKGROUND_CONTEXT as ctx } from "@earendil-works/chord/context";
import { createModels } from "@earendil-works/pi-ai/models";
import { fauxAssistantMessage, fauxProvider } from "@earendil-works/pi-ai/providers/faux";
import { createRegistry } from "@earendil-works/pi-durable";
import { nodeHost } from "./node-host.mjs";
import { openRuntime } from "./runtime.mjs";
import { Memory } from "./memory.mjs";
import { listenHttp } from "./http-host.mjs";
import { resolveSessionStorage } from "./storage.mjs";

test("terminal and HTTP share context, durable request IDs and authoritative answers across reopen", async t => {
  const dir = await realpath(await mkdtemp(join(tmpdir(), "companyos-hosts-")));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const workspace = join(dir, "workspace");
  await mkdir(workspace);
  const config = await resolveSessionStorage({ COMPANYOS_DATA_HOME: join(dir, "data"), COMPANYOS_SESSION: "portable" }, workspace);
  const faux = fauxProvider();
  const models = createModels();
  models.setProvider(faux.provider);
  const agent = { model: { provider: faux.provider.id, modelId: faux.getModel().id } };
  const requests = [];
  const open = () => openRuntime(nodeHost(config, { agent, openMemory: path => Memory.open(path, {
    summarize: async () => fauxAssistantMessage("short summary"),
  }) }), { models, registry: createRegistry(), agent }, ctx);
  let runtime = await open();
  let http;
  try {
    faux.setResponses([request => { requests.push(request.messages); return fauxAssistantMessage("terminal answer"); }]);
    assert.equal((await runtime.submit("remember the terminal", "terminal-1")).text, "terminal answer");
    await runtime.close();
    runtime = await open();
    const token = "test-token-for-local-host";
    http = await listenHttp(runtime, { token, port: 0 });
    const url = `http://127.0.0.1:${http.address.port}`;
    assert.equal(http.address.address, "127.0.0.1");
    assert.equal((await fetch(`${url}/status`)).status, 401);
    const headers = { authorization: `Bearer ${token}`, "content-type": "application/json" };
    assert.equal((await fetch(`${url}/chat`, { method: "POST", headers, body: "{}" })).status, 400);
    assert.equal((await fetch(`${url}/chat`, { method: "POST", headers, body: "x".repeat(100001) })).status, 413);
    faux.setResponses([request => { requests.push(request.messages); return fauxAssistantMessage("HTTP answer"); }]);
    const post = () => fetch(`${url}/chat`, { method: "POST", headers,
      body: JSON.stringify({ content: "what was remembered?", requestId: "http-1" }) });
    const first = await (await post()).json();
    assert.equal(first.text, "HTTP answer");
    assert.match(JSON.stringify(requests.at(-1)), /remember the terminal/);
    const retry = await (await post()).json();
    assert.equal(retry.id, first.id, "request retries recover the original submission");
    assert.equal(retry.text, first.text);
    assert.equal(requests.length, 2, "retry makes no additional provider request");
    let releaseAnswer;
    let started;
    const gate = new Promise(resolve => { releaseAnswer = resolve; });
    const answering = new Promise(resolve => { started = resolve; });
    faux.setResponses([async request => {
      requests.push(request.messages); started(); await gate;
      return fauxAssistantMessage("answer delivered before shutdown");
    }]);
    const active = fetch(`${url}/chat`, { method: "POST", headers,
      body: JSON.stringify({ content: "finish this turn", requestId: "drain-1" }) })
      .then(response => response.json(), error => ({ error: error.message }));
    await answering;
    let stopped = false;
    const closing = http.close().then(() => { stopped = true; });
    try {
      await new Promise(resolve => setTimeout(resolve, 20));
      assert.equal(stopped, false, "shutdown waits for the accepted HTTP turn");
    } finally { releaseAnswer(); }
    assert.equal((await active).text, "answer delivered before shutdown");
    await closing; http = undefined;
    await runtime.close();
    runtime = await open();
    assert.equal((await runtime.submit("what was remembered?", "http-1")).text, "HTTP answer");
    assert.equal(requests.length, 3, "deduplication survives another host restart");
  } finally { await http?.close(); await runtime.close(); }
});

test("HTTP validates host options before opening a socket", async () => {
  await assert.rejects(listenHttp({}, { token: "short" }), /TOKEN/);
  await assert.rejects(listenHttp({}, { token: "long-enough-test-token", port: -1 }), /port/);
});
