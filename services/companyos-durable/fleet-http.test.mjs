import assert from "node:assert/strict";
import { test } from "node:test";
import { BACKGROUND_CONTEXT as ctx } from "@earendil-works/chord/context";
import { createModels } from "@earendil-works/pi-ai/models";
import { fauxAssistantMessage, fauxProvider } from "@earendil-works/pi-ai/providers/faux";
import { createRegistry, MemoryStorage } from "@earendil-works/pi-durable";
import { openRuntime } from "./runtime.mjs";
import { listenHttp } from "./http-host.mjs";

test("authenticated HTTP fleet returns durable child transcripts and schedules", async () => {
  const faux = fauxProvider(); const models = createModels(); models.setProvider(faux.provider);
  const agent = { model: { provider: faux.provider.id, modelId: faux.getModel().id } };
  const runtime = await openRuntime({ acquire: async () => ({ storage: new MemoryStorage(), agent, close() {} }) },
    { models, registry: createRegistry(), agent }, ctx);
  let http;
  try {
    faux.setResponses([fauxAssistantMessage("review complete")]);
    const child = await runtime.subagents.spawn(runtime.root.id, { name: "review", prompt: "inspect it", run_in_background: false }, ctx);
    http = await listenHttp(runtime, { token: "fleet-test-local-token", port: 0 });
    const base = `http://127.0.0.1:${http.address.port}`;
    const headers = { authorization: "Bearer fleet-test-local-token", "content-type": "application/json" };
    assert.equal((await fetch(`${base}/agents`)).status, 401);
    const fleet = await (await fetch(`${base}/agents`, { headers })).json();
    assert.equal(fleet.agents[0].name, "main");
    assert.equal(fleet.agents[1].name, "review");
    assert.equal(fleet.agents[1].status, "completed");
    const transcript = await (await fetch(`${base}/agents/${child.id}`, { headers })).json();
    assert.match(JSON.stringify(transcript.entries), /review complete/);
    assert.deepEqual(await (await fetch(`${base}/schedules`, { headers })).json(), { jobs: [] });
    const invalid = await fetch(`${base}/agents/control`, { method: "POST", headers, body: JSON.stringify({ id: child.id, action: "steer", message: "change it" }) });
    assert.equal(invalid.status, 400, "steering requires a stable request ID");
  } finally { await http?.close(); await runtime.close(); }
});
