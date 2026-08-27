import assert from "node:assert/strict";
import test from "node:test";

import { CompanyOsDesktopClient, DesktopAdapterUnavailableError } from "./client.js";
import type { DesktopMcpConfig } from "./config.js";

const COMPANY_ID = "00000000-0000-4000-8000-000000000001";
const RUN_ID = "00000000-0000-4000-8000-000000000002";
const ADAPTER_ID = "00000000-0000-4000-8000-000000000003";
const FRAME_ID = "00000000-0000-4000-8000-000000000010";
const SNAPSHOT_ID = "00000000-0000-4000-8000-000000000011";
const POST_FRAME_ID = "00000000-0000-4000-8000-000000000012";
const POST_SNAPSHOT_ID = "00000000-0000-4000-8000-000000000013";
const OBSERVED_AT = "2026-08-26T12:00:00.000Z";

const config: DesktopMcpConfig = {
  apiBase: "http://company.test",
  bearerToken: "transport-secret",
  companyId: COMPANY_ID,
  principalCompanyId: COMPANY_ID,
  principalToken: "principal-secret",
  runId: RUN_ID,
  runGrant: "run-grant",
  runGrantSignature: "run-signature",
  adapterId: ADAPTER_ID,
  adapterGeneration: 7,
};

type RecordedRequest = { url: string; method: string; headers: Headers; body?: unknown };

function mockFetch(responses: unknown[]) {
  const requests: RecordedRequest[] = [];
  const queue = [...responses];
  const fetchImpl: typeof fetch = async (input, init) => {
    requests.push({
      url: input.toString(),
      method: init?.method ?? "GET",
      headers: new Headers(init?.headers),
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    return new Response(JSON.stringify(queue.shift()), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  };
  return { fetchImpl, requests };
}

function healthy() {
  return {
    schema: "hsm.company_os.desktop_control_readiness.v1",
    healthy: true,
    company_id: COMPANY_ID,
    run_id: RUN_ID,
    adapter_id: ADAPTER_ID,
    adapter_generation: 7,
  };
}

test("observe rechecks server-observed adapter health and forwards every authority binding", async () => {
  const { fetchImpl, requests } = mockFetch([
    healthy(),
    { frame_id: FRAME_ID, snapshot_id: SNAPSHOT_ID },
    { accepted: true },
  ]);
  const client = new CompanyOsDesktopClient(config, {
    fetchImpl,
    now: () => new Date(OBSERVED_AT),
  });
  const input = { idempotency_key: "observe-1" };

  assert.deepEqual(await client.observe(input), { frame_id: FRAME_ID, snapshot_id: SNAPSHOT_ID });
  assert.equal(requests.length, 3);
  assert.equal(
    requests[0].url,
    `http://company.test/api/company/companies/${COMPANY_ID}/desktop-control/readiness`,
  );
  assert.equal(
    requests[1].url,
    `http://company.test/api/company/companies/${COMPANY_ID}/agent-runs/${RUN_ID}/desktop-control/observe`,
  );
  assert.equal(
    requests[2].url,
    `http://company.test/api/company/companies/${COMPANY_ID}/setup-readiness/observations`,
  );
  for (const request of requests) {
    assert.equal(request.headers.get("authorization"), "Bearer transport-secret");
    assert.equal(request.headers.get("x-hsm-principal-token"), "principal-secret");
    assert.equal(request.headers.get("x-hsm-principal-company-id"), COMPANY_ID);
    assert.equal(request.headers.get("x-hsm-run-capability-grant"), "run-grant");
    assert.equal(request.headers.get("x-hsm-run-capability-signature"), "run-signature");
    assert.equal(request.headers.get("x-hsm-desktop-adapter-id"), ADAPTER_ID);
    assert.equal(request.headers.get("x-hsm-desktop-adapter-generation"), "7");
  }
  assert.deepEqual(requests[1].body, {
    schema: "hsm.company_os.desktop_observe.v1",
    idempotency_key: "observe-1",
  });
  assert.deepEqual(requests[2].body, {
    kind: "desktop_bridge",
    status: "ready",
    observed_at: OBSERVED_AT,
    idempotency_key: "observe-1",
    instance_id: ADAPTER_ID,
    protocol: "desktop_mcp_v1",
    operation: "company_os_desktop_observe",
    frame_id: FRAME_ID,
    snapshot_id: SNAPSHOT_ID,
  });
});

test("a stale or unhealthy readiness projection refuses before desktop dispatch", async () => {
  for (const readiness of [
    { ...healthy(), healthy: false },
    { ...healthy(), company_id: "00000000-0000-4000-8000-000000000099" },
    { ...healthy(), adapter_generation: 8 },
    { ...healthy(), run_id: "00000000-0000-4000-8000-000000000099" },
    { ...healthy(), adapter_id: "00000000-0000-4000-8000-000000000099" },
  ]) {
    const { fetchImpl, requests } = mockFetch([readiness]);
    const client = new CompanyOsDesktopClient(config, { fetchImpl });
    await assert.rejects(
      () => client.observe({ idempotency_key: "observe-1" }),
      DesktopAdapterUnavailableError,
    );
    assert.equal(requests.length, 1);
  }
});

test("computer forwards one parsed frame-fenced action in the central wire schema", async () => {
  const response = {
    state: "settled",
    settlement: {
      outcome: "success",
      post_frame_id: POST_FRAME_ID,
      post_snapshot_id: POST_SNAPSHOT_ID,
    },
  };
  const { fetchImpl, requests } = mockFetch([healthy(), response, { accepted: true }]);
  const client = new CompanyOsDesktopClient(config, {
    fetchImpl,
    now: () => new Date(OBSERVED_AT),
  });
  const input = {
    idempotency_key: "computer-1",
    operation: "click" as const,
    frame_id: FRAME_ID,
    x: 2,
    y: 3,
  };

  assert.deepEqual(await client.computer(input), response);
  assert.equal(
    requests[1].url,
    `http://company.test/api/company/companies/${COMPANY_ID}/agent-runs/${RUN_ID}/desktop-control/computer`,
  );
  assert.deepEqual(requests[1].body, {
    schema: "hsm.company_os.desktop_computer.v1",
    ...input,
  });
  assert.deepEqual(requests[2].body, {
    kind: "desktop_bridge",
    status: "ready",
    observed_at: OBSERVED_AT,
    idempotency_key: "computer-1",
    instance_id: ADAPTER_ID,
    protocol: "desktop_mcp_v1",
    operation: "company_os_desktop_computer",
    frame_id: POST_FRAME_ID,
    snapshot_id: POST_SNAPSHOT_ID,
  });
});

test("construction and failed desktop calls never publish ready evidence", async () => {
  const requests: RecordedRequest[] = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    requests.push({
      url: input.toString(),
      method: init?.method ?? "GET",
      headers: new Headers(init?.headers),
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    if (requests.length === 1) {
      return new Response(JSON.stringify(healthy()), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    return new Response(JSON.stringify({ error: "desktop failed" }), {
      status: 503,
      headers: { "content-type": "application/json" },
    });
  };
  const client = new CompanyOsDesktopClient(config, { fetchImpl });
  assert.equal(requests.length, 0, "process/client startup must not publish readiness");
  await assert.rejects(
    () => client.observe({ idempotency_key: "observe-failure" }),
    /HTTP 503/,
  );
  assert.equal(requests.length, 2);
  assert.equal(requests.some((request) => request.url.endsWith("/setup-readiness/observations")), false);
});

test("client pins all requests to the configured API origin and refuses redirects", async () => {
  const requests: Array<{ input: URL | RequestInfo; init?: RequestInit }> = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    requests.push({ input, init });
    return new Response(JSON.stringify(healthy()), {
      headers: { "content-type": "application/json" },
    });
  };
  const client = new CompanyOsDesktopClient(config, { fetchImpl });
  await client.readiness();
  assert.equal(new URL(requests[0].input.toString()).origin, "http://company.test");
  assert.equal(requests[0].init?.redirect, "error");
});
