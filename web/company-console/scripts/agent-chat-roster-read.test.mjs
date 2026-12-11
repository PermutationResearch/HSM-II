import assert from "node:assert/strict";
import test from "node:test";

import { executeAgentChatTurnImplementation } from "../app/lib/agent-chat-stream-server.ts";

const companyId = "66666666-6666-4666-8666-666666666666";

// A host-selected binding needs no adopted-model read, so the first Company OS
// call a turn makes is the roster lookup for its companion.
const hostBinding = {
  schema: "hsm.company_os.host_model_binding.v1",
  provider: "openrouter",
  model: "openrouter/openai/gpt-oss-120b:free",
  effective_model: "openrouter/openai/gpt-oss-120b:free",
  source: "zeron_selected",
  attestation: { authority: "zeron", reference: "test:roster-read" },
  fallback_policy: "deny",
  requested_model: null,
};

const json = (status, body) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

// Stub the roster and skills reads and return the turn's first error event.
async function firstTurnError(t, rosterResponse) {
  const realFetch = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = realFetch;
  });
  globalThis.fetch = async (input) => {
    const url = String(input instanceof Request ? input.url : input);
    if (url.endsWith(`/api/company/companies/${companyId}/agents`)) return rosterResponse();
    if (url.endsWith(`/api/company/companies/${companyId}/skills`)) return json(200, []);
    throw new Error(`unexpected upstream call ${url}`);
  };
  const events = [];
  await executeAgentChatTurnImplementation(
    {
      taskId: "77777777-7777-4777-8777-777777777777",
      persona: "operator",
      companyId,
      notes: [{ at: new Date().toISOString(), actor: "operator", text: "Say hello." }],
      hostModelBinding: hostBinding,
    },
    async (line) => {
      events.push(line);
    },
  );
  const error = events.find((event) => event.type === "error");
  assert.ok(error, `the turn should stop with an error event: ${JSON.stringify(events)}`);
  return error;
}

test("a refused roster read reports its status, not a missing companion", async (t) => {
  const error = await firstTurnError(t, () =>
    json(401, {
      code: "principal_token_invalid",
      error: "invalid, expired, revoked, or inactive principal token",
    }),
  );
  assert.equal(error.code, "company_roster_unreadable", `wrong cause: ${JSON.stringify(error)}`);
  assert.equal(error.http_status, 401, "a refused principal must reach the caller as 401");
  assert.match(error.message, /HTTP 401 \(principal_token_invalid\)/);
});

test("a readable roster without the persona still reports a missing companion", async (t) => {
  const error = await firstTurnError(t, () =>
    json(200, [{ id: "a1", name: "nova", role: "worker", status: "active" }]),
  );
  assert.equal(error.code, "companion_history_identity_unavailable");
  assert.equal(error.http_status, 409);
});
