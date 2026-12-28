import assert from "node:assert/strict";
import test from "node:test";

import {
  executeAgentChatTurnImplementation,
  resolveAgentChatHostModelBinding,
} from "../app/lib/agent-chat-stream-server.ts";
import { emitNotebookContextForTurn } from "../app/lib/agent-chat-stream-context.ts";
import { withCompanyOsPrincipal } from "../app/lib/company-os-server-auth.ts";
import { fetchNotebookSourcesAt } from "../app/lib/notebook-sources.ts";

const companyId = "44444444-4444-4444-8444-444444444444";
const adoptedModel = "openrouter/fixture/model:free";

test("notebook retrieval forwards the turn principal only to its company", async (t) => {
  const prior = process.env.HSM_COMPANY_API_BEARER_TOKEN;
  t.after(() => {
    if (prior === undefined) delete process.env.HSM_COMPANY_API_BEARER_TOKEN;
    else process.env.HSM_COMPANY_API_BEARER_TOKEN = prior;
  });
  process.env.HSM_COMPANY_API_BEARER_TOKEN = "mock-bearer";
  const requests = [];
  t.mock.method(globalThis, "fetch", async (input, init) => {
    const headers = new Headers(init?.headers);
    requests.push({ url: String(input), headers });
    return Response.json({
      matches: [{ id: "note", supporting_chunks: [{ text: "Workspace evidence" }] }],
    });
  });

  const events = [];
  const write = async (event) => {
    events.push(event);
  };
  await withCompanyOsPrincipal(
    "mock-principal",
    async () => {
      const { block } = await emitNotebookContextForTurn(write, companyId, "project files");
      assert.match(block, /Workspace evidence/);
      await emitNotebookContextForTurn(write, "55555555-5555-4555-8555-555555555555", "other");
      await fetchNotebookSourcesAt("", companyId, "browser");
    },
    companyId,
  );
  assert.equal(events[0].type, "notebook_sources");
  assert.equal(events[0].sources[0].id, "note");
  const [bound, other, browser] = requests;
  assert.equal(
    new URL(bound.url).pathname,
    `/api/company/companies/${companyId}/memory/retrieval-debug`,
  );
  assert.equal(bound.headers.get("authorization"), "Bearer mock-bearer");
  assert.equal(bound.headers.get("x-hsm-principal-token"), "mock-principal");
  assert.equal(other.headers.has("x-hsm-principal-token"), false);
  assert.ok(browser.url.startsWith("/api/company/"));
  assert.equal(browser.headers.has("authorization"), false);
  assert.equal(browser.headers.has("x-hsm-principal-token"), false);
});

function companyAdoptedBinding(model = adoptedModel) {
  return {
    schema: "hsm.company_os.host_model_binding.v1",
    provider: "openrouter",
    model,
    effective_model: model,
    source: "company_adopted_fallback",
    attestation: { authority: "company_os", reference: `company_active_model:${model}` },
    fallback_policy: "company_adopted",
    fallback_reason: "fixture",
    requested_model: null,
  };
}

// Stub the Company OS active-model read and return the first event the turn
// writes. The binding check runs before any other upstream call, so any other
// request is a test failure.
async function firstTurnEvent(t, activeModelResponse) {
  const realFetch = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = realFetch;
  });
  globalThis.fetch = async (input) => {
    const url = String(input instanceof Request ? input.url : input);
    assert.match(
      url,
      new RegExp(`/api/company/companies/${companyId}/models/active$`),
      `unexpected upstream call ${url}`,
    );
    return activeModelResponse();
  };
  const events = [];
  await executeAgentChatTurnImplementation(
    {
      taskId: "55555555-5555-4555-8555-555555555555",
      persona: "operator",
      companyId,
      notes: [{ at: new Date().toISOString(), actor: "operator", text: "Say hello." }],
      hostModelBinding: companyAdoptedBinding(),
    },
    async (line) => {
      events.push(line);
    },
  );
  assert.ok(events.length > 0, "the turn should write at least one event");
  return events[0];
}

const json = (status, body) => () =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

test("a refused active-model read reports the upstream status, not a model contradiction", async (t) => {
  const event = await firstTurnEvent(
    t,
    json(401, {
      code: "principal_token_invalid",
      error: "invalid, expired, revoked, or inactive principal token",
    }),
  );
  assert.equal(event.type, "error");
  assert.equal(event.http_status, 401, "a refused principal must reach the caller as 401, not 409");
  assert.match(
    event.message,
    /returned HTTP 401 \(principal_token_invalid\)/,
    `message should name the refusal: ${event.message}`,
  );
  assert.doesNotMatch(
    event.message,
    /contradiction/,
    "a failed read is not evidence of a model mismatch",
  );
});

test("a matching model name alone cannot mint run authority", async (t) => {
  const event = await firstTurnEvent(t, json(200, { active_model: adoptedModel }));
  assert.equal(event.http_status, 409);
  assert.match(event.message, /host_model_binding_contradiction/);
});

test("a fresh read supplies the reason recorded for an admitted turn", async (t) => {
  const original = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = original;
  });
  const active = { ...companyAdoptedBinding(), fallback_reason: "server-issued" };
  globalThis.fetch = json(200, { active_model: adoptedModel, host_model_binding: active });
  assert.deepEqual(
    await resolveAgentChatHostModelBinding(companyId, companyAdoptedBinding()),
    active,
  );
});

test("a genuinely different adopted model is still a contradiction", async (t) => {
  const event = await firstTurnEvent(t, json(200, { active_model: "openrouter/other/model:free" }));
  assert.equal(event.type, "error");
  assert.equal(event.http_status, 409);
  assert.match(event.message, /host_model_binding_contradiction/);
});

test("a matching model name does not authorize a different inference provider", async (t) => {
  const event = await firstTurnEvent(
    t,
    json(200, {
      active_model: adoptedModel,
      host_model_binding: { ...companyAdoptedBinding(), provider: "vllm" },
    }),
  );
  assert.equal(event.type, "error");
  assert.equal(event.http_status, 409);
  assert.match(event.message, /host_model_binding_contradiction/);
});
