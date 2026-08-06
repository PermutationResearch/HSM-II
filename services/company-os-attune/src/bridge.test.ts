import assert from "node:assert/strict";
import { test } from "node:test";
import { CompanyOsReadBridge, READ_QUERIES } from "./bridge.js";

const COMPANY = "11111111-1111-1111-1111-111111111111";

function recordingFetch(body: unknown = { tasks: [] }) {
  const calls: { url: string; headers: Record<string, string> }[] = [];
  const impl = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = input instanceof URL ? input.toString() : String(input);
    const headers: Record<string, string> = {};
    new Headers(init?.headers).forEach((value, key) => {
      headers[key] = value;
    });
    calls.push({ url, headers });
    return new Response(JSON.stringify(body), { status: 200 });
  }) as unknown as typeof fetch;
  return { calls, impl };
}

function bridge(overrides: Record<string, unknown> = {}, fetchImpl?: typeof fetch) {
  return new CompanyOsReadBridge(
    {
      apiBase: "http://127.0.0.1:3847",
      bearerToken: "bearer-token",
      defaultCompanyId: COMPANY,
      ...overrides,
    },
    fetchImpl,
  );
}

test("rejects any query that is not on the allowlist", async () => {
  const response = await bridge().handle({ callId: "c1", query: "tasks_delete" });
  assert.equal(response.ok, false);
  assert.match((response as { error: string }).error, /unknown query/);
});

test("does not expose a prototype-chain property as a query", async () => {
  const response = await bridge().handle({ callId: "c1", query: "constructor" });
  assert.equal(response.ok, false);
  assert.match((response as { error: string }).error, /unknown query/);
});

test("every allowlisted query is a GET under /api/company/", () => {
  for (const [name, spec] of Object.entries(READ_QUERIES)) {
    assert.ok(spec.path.startsWith("/api/company/"), `${name} escapes the company API surface`);
  }
});

test("refuses path parameters that could traverse or inject", async () => {
  const rejected = ["../../admin", "a/b", "x?y=1", "tok en"];
  for (const value of rejected) {
    const response = await bridge().handle({ callId: "c", query: "company", params: { companyId: value } });
    assert.equal(response.ok, false, `expected ${value} to be rejected`);
    assert.match((response as { error: string }).error, /unsupported value/);
  }
});

// `encodeURIComponent` does not encode ".", so a bare dot segment used to survive substitution
// and let `new URL()` normalize the template's own fixed segments away — e.g.
// task_events{companyId:".."} resolved to /api/company/tasks/:taskId/events, a real route with
// no company scoping, with the bearer attached. Neither may ever reach the network again.
test("refuses dot-segment parameters that would normalize the template away", async () => {
  for (const value of ["..", ".", "..."]) {
    for (const query of ["company", "dashboard", "tasks"]) {
      const response = await bridge().handle({ callId: "c", query, params: { companyId: value } });
      assert.equal(response.ok, false, `expected ${query}{companyId:"${value}"} to be rejected`);
      assert.match((response as { error: string }).error, /unsupported value/);
    }
  }
});

test("a dot-segment cannot escape a two-placeholder template", async () => {
  const { calls, impl } = recordingFetch();
  const escapes = [
    { query: "task_events", params: { companyId: "..", taskId: "11111111-1111-1111-1111-111111111111" } },
    { query: "run_events", params: { companyId: "..", runId: ".." } },
    { query: "agent_run", params: { companyId: "..", runId: "admin-export" } },
  ];
  for (const { query, params } of escapes) {
    const response = await bridge({}, impl).handle({ callId: "c", query, params });
    assert.equal(response.ok, false, `expected ${query} to be rejected`);
  }
  assert.deepEqual(calls, [], "no escaping request may reach the network");
});

test("every resolved request stays under its own query template", async () => {
  const { calls, impl } = recordingFetch();
  await bridge({}, impl).handle({ callId: "c", query: "tasks", params: { limit: 5 } });
  assert.equal(calls.length, 1);
  assert.equal(new URL(calls[0].url).pathname, `/api/company/companies/${COMPANY}/tasks`);
});

test("fills the company id from configuration and encodes it into the path", async () => {
  const { calls, impl } = recordingFetch();
  await bridge({}, impl).read("tasks", { limit: 25 });
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, `http://127.0.0.1:3847/api/company/companies/${COMPANY}/tasks?limit=25`);
});

test("drops unknown search parameters instead of forwarding them", async () => {
  const { calls, impl } = recordingFetch();
  await bridge({}, impl).read("tasks", { limit: 5, confirm: "true", actor: "root" });
  assert.equal(calls[0].url, `http://127.0.0.1:3847/api/company/companies/${COMPANY}/tasks?limit=5`);
});

test("coerces numeric search parameters and rejects non-numbers", async () => {
  const { calls, impl } = recordingFetch();
  const client = bridge({}, impl);
  await client.read("tasks", { limit: "40" });
  assert.match(calls[0].url, /limit=40$/);
  await assert.rejects(() => client.read("tasks", { limit: "many" }), /must be a number/);
});

test("sends the bearer token but never leaks it to the caller", async () => {
  const { calls, impl } = recordingFetch();
  await bridge({}, impl).read("health");
  assert.equal(calls[0].headers.authorization, "Bearer bearer-token");
});

test("attaches the principal credential only for its own company", async () => {
  const { calls, impl } = recordingFetch();
  const client = bridge(
    { principalToken: "principal", principalCompanyId: COMPANY, defaultCompanyId: COMPANY },
    impl,
  );
  await client.read("dashboard", {});
  assert.equal(calls[0].headers["x-hsm-principal-token"], "principal");

  const other = "22222222-2222-2222-2222-222222222222";
  await client.read("dashboard", { companyId: other });
  assert.equal(calls[1].headers["x-hsm-principal-token"], undefined);
});

test("surfaces a non-2xx response as an error rather than resolving with the body", async () => {
  const impl = (async () => new Response("forbidden", { status: 403 })) as unknown as typeof fetch;
  const response = await bridge({}, impl).handle({ callId: "c", query: "health" });
  assert.equal(response.ok, false);
  assert.match((response as { error: string }).error, /HTTP 403/);
});

test("requires a company id when none is configured", async () => {
  const response = await bridge({ defaultCompanyId: undefined }).handle({ callId: "c", query: "tasks" });
  assert.equal(response.ok, false);
  assert.match((response as { error: string }).error, /companyId" is required/);
});
