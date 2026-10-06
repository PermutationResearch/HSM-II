import assert from "node:assert/strict";
import test from "node:test";
import { CompanyOsMcpClient } from "../services/company-os-mcp-server/dist/client.js";
import {
  finishTerminalRun,
  grantForSettlement,
  keepTerminalGrantFresh,
  renewTerminalGrant,
} from "./company-os-chat-finish.mjs";

const companyId = "083b7e62-ff0b-47aa-9c89-bf9e09ffd883";
const runId = "980232a6-f7fc-4dae-beab-9492713779d2";
const receiptId = "fe91b438-8a7c-4c60-8736-e851978fd47c";

test("terminal run settlement uses Company OS client authentication and the exact run grant", async () => {
  const requests = [];
  const fakeFetch = async (input, init = {}) => {
    requests.push({ input: String(input), init });
    return new Response(JSON.stringify({ run_id: runId, status: "success", receipt_event_id: receiptId }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  };
  const client = new CompanyOsMcpClient({
    apiBase: "http://127.0.0.1:3847",
    bearerToken: "test-host-transport",
    principalToken: "test-cli-principal",
    principalCompanyId: companyId,
    defaultCompanyId: companyId,
    fetchImpl: fakeFetch,
  });
  const grant = {
    runId,
    claims: { company_id: companyId },
    signed: { payload: "test-run-grant", signature: "test-run-signature" },
  };

  const receipt = await finishTerminalRun(client, grant, 0);
  assert.equal(receipt.receipt_event_id, receiptId);
  assert.equal(requests.length, 1);
  const request = requests[0];
  const headers = new Headers(request.init.headers);
  assert.equal(request.init.method, "POST");
  assert.equal(new URL(request.input).pathname,
    `/api/company/companies/${companyId}/agent-runs/${runId}/capability-actions/finish`);
  assert.equal(headers.get("authorization"), "Bearer test-host-transport");
  assert.equal(headers.get("x-hsm-principal-token"), "test-cli-principal");
  assert.equal(headers.get("x-hsm-principal-company-id"), companyId);
  assert.equal(headers.get("x-hsm-run-capability-grant"), "test-run-grant");
  assert.equal(headers.get("x-hsm-run-capability-signature"), "test-run-signature");
});

const v4RunId = "e32d7547-027f-47a4-8560-e3c6c3eb2615";
const admission = {
  companyId,
  externalRunId: "companyos-terminal:63f78f9c-261d-403a-bf97-00e59ee5775a",
  modelId: "openai-codex/gpt-5.6-sol",
  cwd: "/work/repo",
};

function admittedGrant(grantId, overrides = {}) {
  return {
    idempotent: true,
    run: { id: v4RunId },
    run_capability_grant: {
      payload: `payload-${grantId}`,
      signature: `signature-${grantId}`,
      claims: {
        grant_id: grantId,
        company_id: companyId,
        run_id: v4RunId,
        provider: "omp",
        model: admission.modelId,
        delegable: false,
        workspace_roots: [admission.cwd],
        scopes: ["company_os:tasks"],
        expires_at_unix: 4_102_444_800,
        ...overrides,
      },
    },
  };
}

function recordingClient(responses) {
  const posts = [];
  return {
    posts,
    async post(path, body) {
      posts.push({ path, body });
      const next = responses.shift();
      if (next instanceof Error) throw next;
      return next;
    },
  };
}

const current = { runId: v4RunId, claims: { company_id: companyId } };

test("grant renewal is an idempotent admission retry for the same run", async () => {
  const client = recordingClient([admittedGrant("5b8e4c1a-2f3d-4e5f-8a9b-0c1d2e3f4a5b")]);
  const renewed = await renewTerminalGrant(client, admission, current);
  assert.equal(renewed.claims.grant_id, "5b8e4c1a-2f3d-4e5f-8a9b-0c1d2e3f4a5b");
  assert.deepEqual(client.posts, [{
    path: `/api/company/companies/${companyId}/agent-runs`,
    body: { external_run_id: admission.externalRunId, external_system: "companyos-terminal" },
  }]);
});

test("grant renewal refuses a fresh admission or a different run", async () => {
  const fresh = admittedGrant("5b8e4c1a-2f3d-4e5f-8a9b-0c1d2e3f4a5b");
  fresh.idempotent = false;
  await assert.rejects(renewTerminalGrant(recordingClient([fresh]), admission, current), /did not renew/);
  const widened = admittedGrant("5b8e4c1a-2f3d-4e5f-8a9b-0c1d2e3f4a5b", { workspace_roots: ["/"] });
  await assert.rejects(renewTerminalGrant(recordingClient([widened]), admission, current), /matching signed/);
});

test("a live session keeps the newest grant and reports renewal failures at exit", async () => {
  const issued = [{ id: "a" }, new Error("host unavailable"), { id: "c" }];
  const renew = async () => {
    const next = issued.shift();
    if (next instanceof Error) throw next;
    return next;
  };
  const freshness = keepTerminalGrantFresh(renew, { id: "initial" }, 5);
  const waitFor = async (predicate) => {
    for (let i = 0; i < 200 && !predicate(); i++) await new Promise((r) => setTimeout(r, 2));
  };
  await waitFor(() => freshness.latest().id === "a");
  assert.equal(freshness.latest().id, "a");
  await waitFor(() => freshness.lastError() !== null);
  assert.match(freshness.lastError().message, /host unavailable/);
  assert.equal(freshness.latest().id, "a", "a failed renewal keeps the last good grant");
  await waitFor(() => freshness.latest().id === "c");
  await freshness.stop();
  assert.equal(freshness.latest().id, "c");
  assert.equal(freshness.lastError(), null, "a later success clears the failure");
});

test("settlement renews only a grant that is close to expiry", async () => {
  let renewals = 0;
  const renew = async () => {
    renewals++;
    return { renewed: true };
  };
  const now = 1_000_000;
  const healthy = { claims: { expires_at_unix: now + 30 * 60 } };
  assert.equal(await grantForSettlement(renew, healthy, now), healthy);
  assert.equal(renewals, 0);
  const expiring = { claims: { expires_at_unix: now + 60 } };
  assert.deepEqual(await grantForSettlement(renew, expiring, now), { renewed: true });
  assert.equal(renewals, 1);
});
