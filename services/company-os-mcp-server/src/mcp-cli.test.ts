import assert from "node:assert/strict";
import test from "node:test";

import { CompanyOsMcpClient } from "./client.js";
import { executeMcpCommand, mcpExitCode, parseMcpArgs, renderMcpResult, withChildReason } from "./mcp-cli.js";

function fixture(responses: Record<string, unknown>) {
  const requests: Array<{ method: string; path: string; body?: unknown }> = [];
  const client = new CompanyOsMcpClient({
    apiBase: "https://company.test",
    bearerToken: "test-transport",
    principalToken: "test-principal",
    principalCompanyId: "company-1",
    defaultCompanyId: "company-1",
    actor: "cli-operator",
    fetchImpl: async (input, init) => {
      const path = new URL(input.toString()).pathname;
      const method = init?.method ?? "GET";
      requests.push({ method, path, ...(init?.body ? { body: JSON.parse(String(init.body)) } : {}) });
      const key = `${method} ${path}`;
      if (!(key in responses)) return Response.json({ error: "unexpected request" }, { status: 404 });
      return Response.json(responses[key]);
    },
  });
  return { client, requests };
}

const COMPANY = "/api/company/companies/company-1";
const CONNECTORS = `${COMPANY}/mcp/connectors`;

test("MCP status verifies the company, host, canonical connectors, and real MCP seam", async () => {
  const { client, requests } = fixture({
    [`GET ${COMPANY}`]: { company: { id: "company-1", display_name: "Acme" } },
    "GET /api/company/health": { probe_ok: true },
    [`GET ${CONNECTORS}`]: {
      connectors: [
        { id: "uuid-1", connector_id: "github", provider: "github", status: "configured", enabled: true, oauth: { connected: true } },
        { id: "uuid-2", connector_id: "mail", provider: "mail", status: "disabled", enabled: false, oauth: { status: "not_started" } },
      ],
    },
  });
  const command = parseMcpArgs(["status"]);
  const value = await executeMcpCommand(command, {
    client,
    probe: async (companyId) => {
      assert.equal(companyId, "company-1");
      return [{ name: "company_os_health" }, { name: "company_os_get_company" }];
    },
  }) as Record<string, unknown>;

  assert.equal(value.ok, true);
  assert.deepEqual(value.connectors, { total: 2, enabled: 1 });
  assert.equal(mcpExitCode(command, value), 0);
  assert.match(renderMcpResult(command, value), /Acme \(company-1\)/);
  assert.match(renderMcpResult(command, value), /2 configured, 1 enabled/);
  assert.deepEqual(requests.map((request) => request.path), [COMPANY, "/api/company/health", CONNECTORS]);
});

test("MCP status refuses a tool outside the CLI read-only scope", async () => {
  const { client } = fixture({
    [`GET ${COMPANY}`]: { company: { id: "company-1", display_name: "Acme" } },
    "GET /api/company/health": { probe_ok: true },
    [`GET ${CONNECTORS}`]: { connectors: [] },
  });
  const command = parseMcpArgs(["status"]);
  const value = await executeMcpCommand(command, {
    client,
    probe: async () => [
      { name: "company_os_health" }, { name: "company_os_get_company" },
      { name: "company_os_delete_task" },
    ],
  }) as { ok: boolean; checks: Array<{ id: string; ok: boolean; detail: string }> };
  assert.equal(value.ok, false);
  assert.match(value.checks.find((check) => check.id === "mcp_handshake")?.detail ?? "", /outside the CLI read-only scope/);
});

test("MCP doctor reports a failed host check and does not pretend the handshake ran", async () => {
  const { client } = fixture({ [`GET ${COMPANY}`]: { company: { id: "company-1", display_name: "Acme" } } });
  let probed = false;
  const command = parseMcpArgs(["doctor"]);
  const value = await executeMcpCommand(command, {
    client,
    probe: async () => { probed = true; return []; },
  }) as Record<string, unknown>;

  assert.equal(value.ok, false);
  assert.equal(mcpExitCode(command, value), 10, "a failed doctor check is the check_failed exit");
  assert.equal(probed, false);
  assert.match(renderMcpResult(command, value), /host\s+FAIL/i);
});

test("MCP doctor checks the OMP profile when --client omp is selected", async () => {
  const { client } = fixture({
    [`GET ${COMPANY}`]: { company: { id: "company-1", display_name: "Acme" } },
    "GET /api/company/health": { probe_ok: true },
    [`GET ${CONNECTORS}`]: { connectors: [] },
  });
  const command = parseMcpArgs(["doctor", "--client", "omp"]);
  const value = await executeMcpCommand(command, {
    client,
    probe: async () => [{ name: "company_os_health" }, { name: "company_os_get_company" }],
    ompProfile: async () => { throw new Error("OMP company-os profile is missing"); },
    ompVersion: async () => "omp/18.5.0",
    ompPluginDoctor: async () => {},
  }) as { ok: boolean; checks: Array<{ id: string; ok: boolean; detail: string }> };
  assert.equal(value.ok, false);
  assert.equal(mcpExitCode(command, value), 10, "a failed doctor check is the check_failed exit");
  assert.deepEqual(value.checks.find((check) => check.id === "omp_profile"), {
    id: "omp_profile", ok: false, detail: "OMP company-os profile is missing",
  });
});

test("MCP doctor reports local OMP compatibility checks when the host is unavailable", async () => {
  const { client } = fixture({});
  const command = parseMcpArgs(["doctor", "--client", "omp"]);
  const value = await executeMcpCommand(command, {
    client,
    ompVersion: async () => "omp/18.5.0",
    ompPluginDoctor: async () => { throw new Error("native addon unavailable"); },
    ompProfile: async () => "public companyos stdio profile",
    probe: async () => { throw new Error("handshake should not run"); },
  }) as { ok: boolean; checks: Array<{ id: string; ok: boolean; detail: string }> };
  assert.equal(value.ok, false);
  assert.deepEqual(value.checks.slice(0, 3).map((check) => [check.id, check.ok]), [
    ["omp_version", true], ["omp_plugin_doctor", false], ["omp_profile", true],
  ]);
  assert.match(renderMcpResult(command, value), /native addon unavailable/);
});

test("MCP status prints the failed check reason without requiring JSON", () => {
  const command = parseMcpArgs(["status"]);
  const value = {
    ok: false,
    checks: [{ id: "cli_grant", ok: false, detail: "Not logged in. Run `companyos login` first." }],
    next_step: "Run companyos login, then companyos mcp doctor.",
  };
  assert.match(renderMcpResult(command, value), /CLI grant: Not logged in/);
});

test("MCP tools are the current handshake scope and search filters them", async () => {
  const { client } = fixture({ [`GET ${COMPANY}`]: { company: { id: "company-1", display_name: "Acme" } } });
  const command = parseMcpArgs(["tools", "--search", "task", "--quiet"]);
  const value = await executeMcpCommand(command, {
    client,
    probe: async () => [
      { name: "company_os_health", description: "Read host health" },
      { name: "company_os_get_company", description: "Read selected company" },
      { name: "company_os_list_tasks", description: "List company tasks" },
    ],
  }) as Record<string, unknown>;

  assert.equal(value.scope, "cli_read_only");
  assert.equal(renderMcpResult(command, value), "company_os_list_tasks");
});

test("MCP connector commands use the canonical host routes and useful connector keys", async () => {
  const { client, requests } = fixture({
    [`GET ${CONNECTORS}`]: { connectors: [{ id: "uuid-1", connector_id: "github", provider: "github", status: "configured", oauth: { connected: true } }] },
    [`GET ${CONNECTORS}/github`]: { connector_id: "github", status: "configured" },
    [`GET ${CONNECTORS}/github/resources`]: { connector: "github", resources: [], source: "live_transport" },
    [`GET ${CONNECTORS}/github/prompts`]: { connector: "github", prompts: [] },
  });
  const list = parseMcpArgs(["connectors", "list", "--quiet"]);
  const value = await executeMcpCommand(list, { client });
  assert.equal(renderMcpResult(list, value), "github");
  for (const action of ["show", "resources", "prompts"] as const) {
    await executeMcpCommand(parseMcpArgs(["connectors", action, "github"]), { client });
  }
  assert.deepEqual(requests.map((request) => request.path), [
    CONNECTORS, `${CONNECTORS}/github`, `${CONNECTORS}/github/resources`, `${CONNECTORS}/github/prompts`,
  ]);
});

test("MCP connector lifecycle prints the host receipt and treats a typed refusal as failure", async () => {
  const { client, requests } = fixture({
    [`POST ${CONNECTORS}/github/lifecycle`]: {
      accepted: false, status: "refused", error_code: "mcp_transport_unavailable",
      receipt_id: "receipt-1", result: { message: "no live transport" },
    },
  });
  const command = parseMcpArgs(["connectors", "enable", "github", "--confirm", "--idempotency-key", "enable-1"]);
  const value = await executeMcpCommand(command, { client });
  assert.equal(mcpExitCode(command, value), 1);
  assert.match(renderMcpResult(command, value), /Receipt: receipt-1/);
  assert.deepEqual(requests[0].body, { action: "enable", idempotency_key: "enable-1" });
  assert.throws(() => parseMcpArgs(["connectors", "enable", "github"]), /--confirm/);
});

test("MCP handshake failure names the server's own reason, not only the closed connection", () => {
  const stderr = "starting\nCompany OS OMP MCP: Company OS authentication failed (404): HTTP 404\n";
  const error = withChildReason(new Error("MCP error -32000: Connection closed"), stderr);
  assert.equal(
    error.message,
    "MCP error -32000: Connection closed (server: Company OS OMP MCP: Company OS authentication failed (404): HTTP 404)",
  );
  assert.equal(withChildReason(new Error("closed"), "").message, "closed", "no stderr leaves the message alone");
});

test("MCP doctor's next step after a failed check does not just say to rerun itself", async () => {
  const { client } = fixture({
    [`GET ${COMPANY}`]: { company: { id: "company-1", display_name: "Acme" } },
    "GET /api/company/health": { probe_ok: true },
    [`GET ${CONNECTORS}`]: { connectors: [] },
  });
  const value = await executeMcpCommand(parseMcpArgs(["doctor"]), {
    client,
    probe: async () => { throw new Error("MCP error -32000: Connection closed"); },
  }) as { ok: boolean; next_step?: string; checks: Array<{ id: string; ok: boolean }> };
  assert.equal(value.ok, false);
  assert.equal(value.checks.find((check) => check.id === "mcp_handshake")?.ok, false);
  assert.doesNotMatch(String(value.next_step), /^Run companyos mcp doctor/);
});
