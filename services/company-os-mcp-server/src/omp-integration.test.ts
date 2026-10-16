import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import type { CliAuthService } from "./cli-client.js";
import { parseCliArgs } from "./cli.js";
import { connectCompanyOsOmp, writeOmpCompanyProfile } from "./omp-integration.js";

test("OMP connection uses its own CLI command and agent-directory option", () => {
  assert.deepEqual(parseCliArgs(["connect", "omp", "--agent-dir", "/tmp/omp-agent"]), {
    kind: "connect_omp",
    agentDir: "/tmp/omp-agent",
  });
  assert.throws(() => parseCliArgs(["connect", "omp", "--no-start"]), /connect omp does not accept --no-start/);
});

test("OMP profile refresh preserves other servers and contains no credential", async () => {
  const agentDir = mkdtempSync(join(tmpdir(), "companyos-omp-profile-"));
  const profile = join(agentDir, "mcp.json");
  writeFileSync(profile, JSON.stringify({ mcpServers: { other: { command: "other-mcp" } }, theme: "dark" }));
  await writeOmpCompanyProfile(agentDir);
  const first = JSON.parse(readFileSync(profile, "utf8"));
  assert.deepEqual(first.mcpServers.other, { command: "other-mcp" });
  assert.deepEqual(first.mcpServers["company-os"], {
    type: "stdio",
    command: "companyos",
    args: ["mcp", "serve", "--stdio"],
  });
  assert.equal(first.theme, "dark");
  assert.doesNotMatch(JSON.stringify(first), /(?:bearer|principal_token|refresh_token|run_grant)/i);
  await writeOmpCompanyProfile(agentDir);
  assert.deepEqual(JSON.parse(readFileSync(profile, "utf8")), first);
});

test("OMP connection refuses a missing CLI grant before writing a profile", async () => {
  const agentDir = mkdtempSync(join(tmpdir(), "companyos-omp-no-session-"));
  const auth: CliAuthService = {
    login: async () => ({}),
    loginDevice: async () => ({}),
    status: async () => ({}),
    logout: async () => ({}),
    access: async () => { throw new Error("Not logged in. Run `companyos login` first."); },
  };
  await assert.rejects(
    () => connectCompanyOsOmp({ auth, agentDir, env: { HSM_COMPANY_OS_AUTH_HOME: agentDir } }),
    /Not logged in/,
  );
  assert.throws(() => readFileSync(join(agentDir, "mcp.json"), "utf8"), /ENOENT/);
});

test("OMP connection verifies the selected company before probing and installing its profile", async () => {
  const agentDir = mkdtempSync(join(tmpdir(), "companyos-omp-connect-"));
  writeFileSync(join(agentDir, "company-os-active-company.env"), "stale desktop binding", { mode: 0o600 });
  writeFileSync(join(agentDir, "company-os-api.bearer"), "local-transport-bearer\n", { mode: 0o600 });
  const companyId = "44444444-4444-4444-8444-444444444444";
  const requests: string[] = [];
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async (input, init) => {
    requests.push(new URL(String(input)).pathname);
    assert.equal(new Headers(init?.headers).get("x-hsm-principal-company-id"), companyId);
    return Response.json({ company: { id: companyId, display_name: "Test Company" } });
  };
  try {
    const auth: CliAuthService = {
      login: async () => ({}),
      loginDevice: async () => ({}),
      status: async () => ({}),
      logout: async () => ({}),
      access: async (options) => {
        const host = options?.localHost?.();
        return {
          accessToken: "scoped-cli-access",
          apiBase: host?.apiBase ?? "http://127.0.0.1:3847",
          companyId,
          principal: "owner@example.test",
          scopes: ["company_os:tools"],
        };
      },
    };
    let probed = false;
    const result = await connectCompanyOsOmp({
      auth,
      agentDir,
      env: { HSM_COMPANY_OS_AUTH_HOME: agentDir },
      probe: async (id) => {
        assert.equal(id, companyId);
        assert.equal(requests.length, 1, "host identity is checked before MCP probe");
        probed = true;
      },
      doctor: async () => {
        assert.equal(probed, true);
        assert.ok(readFileSync(join(agentDir, "mcp.json"), "utf8").includes("company-os"));
      },
    });
    assert.equal(result.company_id, companyId);
    assert.equal(result.company_name, "Test Company");
    assert.equal(result.principal, "owner@example.test");
    assert.equal(result.authority, "cli_read_only");
    assert.deepEqual(requests, [`/api/company/companies/${companyId}`]);
  } finally {
    globalThis.fetch = originalFetch;
  }
});
