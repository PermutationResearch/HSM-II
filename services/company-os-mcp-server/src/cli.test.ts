import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { ApprovalRequiredError, CompanyOsMcpClient } from "./client.js";
import { executeCli, parseCliArgs } from "./cli.js";

const packageMetadata = JSON.parse(
  readFileSync(new URL("../package.json", import.meta.url), "utf8"),
) as { name: string; version: string };
const packageReference = `${packageMetadata.name}@${packageMetadata.version}`;

function mockFetch(responseBody: unknown) {
  const requests: Array<{ url: string; method: string; body?: unknown }> = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    requests.push({
      url: input.toString(),
      method: init?.method ?? "GET",
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    return new Response(JSON.stringify(responseBody), {
      headers: { "Content-Type": "application/json" },
    });
  };
  return { fetchImpl, requests };
}

test("CLI parser exposes browser login, authentication status, and logout", () => {
  assert.deepEqual(parseCliArgs(["login"]), {
    kind: "login",
    consoleUrl: undefined,
    company: undefined,
    scopes: undefined,
    device: false,
    openBrowser: true,
  });
  assert.deepEqual(
    parseCliArgs([
      "login",
      "--console-url",
      "https://console.example",
      "--company",
      "acme",
      "--scopes",
      "company_os:tasks,company_os:memory",
      "--device",
      "--no-open",
    ]),
    {
      kind: "login",
      consoleUrl: "https://console.example",
      company: "acme",
      scopes: ["company_os:tasks", "company_os:memory"],
      device: true,
      openBrowser: false,
    },
  );
  assert.deepEqual(parseCliArgs(["status"]), { kind: "auth_status" });
  assert.deepEqual(parseCliArgs(["logout"]), { kind: "logout" });
  assert.deepEqual(parseCliArgs(["operator-status"]), {
    kind: "utility",
    utility: "status",
    companyId: undefined,
    runId: undefined,
    limit: undefined,
  });
});

test("CLI company list reads authority and company use reauthorizes the selected context", async () => {
  assert.deepEqual(parseCliArgs(["company", "list"]), { kind: "company_list" });
  assert.deepEqual(parseCliArgs(["company", "use", "company-2"]), {
    kind: "company_use",
    company: "company-2",
  });

  const { fetchImpl, requests } = mockFetch({ companies: [{ id: "company-1" }] });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", fetchImpl });
  assert.deepEqual(await executeCli(parseCliArgs(["company", "list"]), client), {
    companies: [{ id: "company-1" }],
  });
  assert.equal(requests[0]?.url, "http://company.test/api/company/companies");

  const loginInputs: unknown[] = [];
  const auth = {
    login: async (input?: unknown) => {
      loginInputs.push(input);
      return { authenticated: true, company_id: "company-2", credential_store: "os_keychain" };
    },
    loginDevice: async () => ({}),
    status: async () => ({}),
    logout: async () => ({}),
    access: async () => ({ accessToken: "unused", apiBase: "http://company.test", companyId: "company-1", principal: "operator" }),
  };
  assert.deepEqual(await executeCli(parseCliArgs(["company", "use", "company-2"]), undefined, auth), {
    authenticated: true,
    company_id: "company-2",
    credential_store: "os_keychain",
  });
  assert.deepEqual(loginInputs, [{ company: "company-2" }]);
});

test("CLI parser maps operator verbs to bounded canonical commands", () => {
  assert.deepEqual(parseCliArgs(["utilities"]), { kind: "utilities" });
  assert.deepEqual(parseCliArgs(["ps", "--company-id", "company-1", "--limit", "10"]), {
    kind: "ps",
    companyId: "company-1",
    limit: 10,
    taskId: undefined,
    status: undefined,
    offset: undefined,
  });
  assert.deepEqual(parseCliArgs(["diff", "run-1", "frame-a", "frame-b"]), {
    kind: "diff",
    companyId: undefined,
    runId: "run-1",
    fromFrameId: "frame-a",
    toFrameId: "frame-b",
  });
  assert.deepEqual(parseCliArgs(["preview", "run-1", "frame-a", "--operation", "fork"]), {
    kind: "preview",
    companyId: undefined,
    runId: "run-1",
    frameId: "frame-a",
    operation: "fork",
  });
  assert.deepEqual(parseCliArgs(["rewind", "run-1", "frame-a"]), {
    kind: "frame_operation",
    companyId: undefined,
    runId: "run-1",
    frameId: "frame-a",
    operation: "rewind",
  });
  assert.deepEqual(parseCliArgs(["replay", "run-1", "frame-a", "--company-id", "company-1"]), {
    kind: "frame_operation",
    companyId: "company-1",
    runId: "run-1",
    frameId: "frame-a",
    operation: "replay",
  });
  assert.deepEqual(parseCliArgs(["steer", "run-1", "--text", "use the fallback", "--confirm"]), {
    kind: "steer",
    companyId: undefined,
    runId: "run-1",
    text: "use the fallback",
    confirm: true,
  });
});

test("CLI parser validates bounded successor branch input and confirmation is explicit", () => {
  const command = parseCliArgs([
    "prepare-fork",
    "run-1",
    "frame-1",
    "--source-checkpoint-id",
    "checkpoint-1",
    "--branches",
    JSON.stringify([
      { label: "primary", workspace_slug: "workspace-primary", budget_scope: "fork/primary" },
      { label: "alternate", workspace_slug: "workspace-alternate", budget_scope: "fork/alternate" },
    ]),
  ]);
  assert.equal(command.kind, "prepare_fork");
  if (command.kind === "prepare_fork") {
    assert.equal(command.confirm, false);
    assert.equal(command.branches.length, 2);
  }
  assert.throws(
    () => parseCliArgs(["preview", "run-1", "frame-1", "--operation", "execute"]),
    /--operation must be rewind, fork, or replay/,
  );
});

test("CLI executes the canonical run-story route without reshaping its payload", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.run_story.v1",
    terminality: { status: "succeeded" },
    legal_actions: [],
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const value = await executeCli(parseCliArgs(["what", "run-1"]), client);
  assert.deepEqual(value, {
    schema: "hsm.company_os.run_story.v1",
    terminality: { status: "succeeded" },
    legal_actions: [],
  });
  assert.equal(requests[0].method, "GET");
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/agent-runs/run-1/story",
  );
});

test("CLI mutation commands reuse the existing strict confirmation gate", async () => {
  const { fetchImpl, requests } = mockFetch({ schema: "hsm.company_os.run_fork_gate_selection.v1" });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const command = parseCliArgs([
    "select-winner",
    "fork-1",
    "branch-1",
    "--rationale",
    "stronger evidence",
  ]);
  await assert.rejects(() => executeCli(command, client), /Approval confirmation required/);
  assert.equal(requests.length, 0);
  assert.equal(command.kind, "select_winner");
  if (command.kind !== "select_winner") throw new Error("parser returned an unexpected command");
  await executeCli({ ...command, confirm: true }, client);
  assert.equal(requests.length, 1);
  assert.equal(requests[0].method, "POST");
  assert.deepEqual(requests[0].body, { winner_branch_id: "branch-1", rationale: "stronger evidence" });
});

test("CLI rewind/replay aliases stay read-only and steer delegates to the governed route", async () => {
  const { fetchImpl, requests } = mockFetch({ schema: "hsm.company_os.operator_alias.v1" });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });

  await executeCli(parseCliArgs(["rewind", "run-1", "frame-a"]), client);
  await executeCli(parseCliArgs(["replay", "run-1", "frame-a"]), client);
  const steer = parseCliArgs(["steer", "run-1", "--text", "use the approved fallback"]);
  await assert.rejects(() => executeCli(steer, client), ApprovalRequiredError);
  if (steer.kind !== "steer") throw new Error("parser returned an unexpected command");
  await executeCli({ ...steer, confirm: true }, client);

  assert.deepEqual(
    requests.map((request) => ({ method: request.method, url: request.url, body: request.body })),
    [
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/frame-a/operations/preview?operation=rewind",
        body: undefined,
      },
      {
        method: "GET",
        url: "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/frame-a/operations/preview?operation=replay",
        body: undefined,
      },
      {
        method: "POST",
        url: "http://company.test/api/company/companies/company-1/runs/run-1/steer",
        body: { text: "use the approved fallback" },
      },
    ],
  );
});

test("connect codex compiles a project-scoped, secret-free integration", async () => {
  const projectDir = mkdtempSync(join(tmpdir(), "companyos-connect-codex-"));
  mkdirSync(join(projectDir, ".codex"));
  writeFileSync(join(projectDir, ".codex", "config.toml"), "[features]\nhooks = true\n", "utf8");

  const authHome = join(projectDir, "company-os-auth");
  const command = parseCliArgs([
    "connect",
    "codex",
    "--project-dir",
    projectDir,
    "--install-dir",
    authHome,
    "--no-start",
  ]);
  const result = await executeCli(command);
  assert.deepEqual(result, {
    host: "codex",
    manifest: join(projectDir, "companyos.integration.json"),
    config: join(projectDir, ".codex", "config.toml"),
    next_step: "Reload Codex in this project, then ask it to start the Company Passport.",
  });

  const manifest = readFileSync(join(projectDir, "companyos.integration.json"), "utf8");
  const config = readFileSync(join(projectDir, ".codex", "config.toml"), "utf8");
  assert.match(manifest, /"transport": "stdio"/);
  assert.match(config, /\[features\]\nhooks = true/);
  assert.match(config, /\[mcp_servers\.company-os\]/);
  assert.match(config, /command = "npx"/);
  assert.match(config, new RegExp(packageReference.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  assert.match(config, new RegExp(`HSMII_HOME = "${authHome.replaceAll("\\", "\\\\")}"`));
  assert.doesNotMatch(`${manifest}\n${config}`, /(?:TOKEN|SECRET|PASSWORD)\s*[=:]/i);
});

test("connect claude merges Company OS into the project MCP config", async () => {
  const projectDir = mkdtempSync(join(tmpdir(), "companyos-connect-claude-"));
  writeFileSync(
    join(projectDir, ".mcp.json"),
    `${JSON.stringify({ mcpServers: { existing: { command: "existing-mcp" } }, projectSetting: true }, null, 2)}\n`,
    "utf8",
  );

  const result = await executeCli(parseCliArgs(["connect", "claude", "--project-dir", projectDir, "--no-start"]));
  assert.deepEqual(result, {
    host: "claude",
    manifest: join(projectDir, "companyos.integration.json"),
    config: join(projectDir, ".mcp.json"),
    next_step: "Reload Claude Code in this project, then ask it to start the Company Passport.",
  });

  const config = JSON.parse(readFileSync(join(projectDir, ".mcp.json"), "utf8"));
  assert.equal(config.projectSetting, true);
  assert.deepEqual(config.mcpServers.existing, { command: "existing-mcp" });
  assert.deepEqual(config.mcpServers["company-os"], {
    type: "stdio",
    command: "npx",
    args: ["--yes", "--package", packageReference, "company-os-mcp-server"],
    env: { HSM_COMPANY_API_BASE: "http://127.0.0.1:3847" },
  });
  assert.doesNotMatch(JSON.stringify(config), /(?:TOKEN|SECRET|PASSWORD)/i);
});

test("connect defaults to companion bootstrap and accepts an explicit config-only mode", () => {
  assert.deepEqual(parseCliArgs(["connect", "codex", "--install-dir", "/tmp/company-os"]), {
    kind: "connect",
    host: "codex",
    projectDir: undefined,
    apiBase: undefined,
    installDir: "/tmp/company-os",
    installer: undefined,
    start: true,
    openBrowser: false,
  });
  const explicitlyOpened = parseCliArgs(["connect", "codex", "--open"]);
  assert.equal(explicitlyOpened.kind === "connect" && explicitlyOpened.openBrowser, true);
  assert.equal(parseCliArgs(["connect", "claude", "--no-start"]).kind, "connect");
  const noStart = parseCliArgs(["connect", "claude", "--no-start"]);
  assert.equal(noStart.kind === "connect" && noStart.start, false);
});
