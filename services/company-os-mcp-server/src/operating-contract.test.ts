import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport } from "@modelcontextprotocol/sdk/client/stdio.js";

import { COMPANY_OS_MCP_OPERATING_CONTRACT } from "./operating-contract.js";

test("MCP initialization instructions carry the complete Company OS operator loop", () => {
  for (const phase of [
    "Identify",
    "Understand",
    "Govern",
    "Simulate",
    "Authorize",
    "Execute",
    "Verify",
    "Record",
  ]) {
    assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, new RegExp(`\\b${phase}\\b`));
  }
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /confirm=true only after explicit operator approval/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /independently re-read/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /company_os_append_task_evidence/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /For read-only questions/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /If no commissioned company exists/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /Never infer either confirmation/);
});

test("MCP initialize handshake publishes the operator contract to clients", async () => {
  const transport = new StdioClientTransport({
    command: process.execPath,
    args: [fileURLToPath(new URL("./entrypoint.js", import.meta.url))],
    stderr: "pipe",
  });
  const client = new Client({ name: "operator-contract-test", version: "1.0.0" });

  try {
    await client.connect(transport);
    assert.equal(client.getInstructions(), COMPANY_OS_MCP_OPERATING_CONTRACT);
    const tools = await client.listTools();
    const evidenceTool = tools.tools.find((tool) => tool.name === "company_os_append_task_evidence");
    assert.ok(evidenceTool, "task-trail evidence tool must be advertised");
    assert.match(evidenceTool.description ?? "", /independently re-reading/);
    assert.deepEqual(evidenceTool.inputSchema.required, [
      "task_id",
      "summary",
      "operation_id",
      "verification",
    ]);
    const vocabularyTool = tools.tools.find((tool) => tool.name === "company_os_operator_vocabulary");
    assert.ok(vocabularyTool, "Phase 7 operator vocabulary must be advertised");
    assert.match(vocabularyTool.description ?? "", /server-authored/);
    assert.deepEqual(vocabularyTool.inputSchema.required ?? [], []);
    const utilityTool = tools.tools.find((tool) => tool.name === "company_os_operator_utilities");
    assert.ok(utilityTool, "operator utility map must be advertised");
    assert.match(utilityTool.description ?? "", /doctor\/status\/usage/);
    const runtimeControlTool = tools.tools.find((tool) => tool.name === "company_os_runtime_control");
    assert.ok(runtimeControlTool, "typed runtime control must be advertised");
    assert.match(runtimeControlTool.description ?? "", /typed control/);
    assert.deepEqual(runtimeControlTool.inputSchema.required, ["run_id", "operation", "idempotency_key"]);
    for (const lifecycleTool of [
      "company_os_mcp_connectors",
      "company_os_mcp_connector",
      "company_os_mcp_resources",
      "company_os_mcp_prompts",
      "company_os_mcp_lifecycle",
      "company_os_mcp_elicitation",
    ]) {
      assert.ok(tools.tools.some((tool) => tool.name === lifecycleTool), `${lifecycleTool} must be advertised`);
    }
    const storyTool = tools.tools.find((tool) => tool.name === "company_os_run_story");
    assert.ok(storyTool, "server-authoritative run story must be advertised");
    assert.match(storyTool.description ?? "", /server-authoritative run story/);
    assert.deepEqual(storyTool.inputSchema.required, ["run_id"]);
    for (const alias of [
      "company_os_ps",
      "company_os_inspect",
      "company_os_what",
      "company_os_why",
      "company_os_timeline",
      "company_os_diff",
      "company_os_preview",
      "company_os_rewind",
      "company_os_replay",
      "company_os_steer",
    ]) {
      assert.ok(tools.tools.some((tool) => tool.name === alias), `${alias} must be advertised`);
    }
    const framePreviewTool = tools.tools.find(
      (tool) => tool.name === "company_os_workflow_frame_operation_preview",
    );
    assert.ok(framePreviewTool, "frame operation preview must be advertised");
    assert.match(framePreviewTool.description ?? "", /read-only/);
    const forkTool = tools.tools.find((tool) => tool.name === "company_os_prepare_successor_fork");
    assert.ok(forkTool, "successor preparation must be advertised");
    assert.match(forkTool.description ?? "", /confirm=true/);
    const gateTool = tools.tools.find((tool) => tool.name === "company_os_select_run_fork_winner");
    assert.ok(gateTool, "Gate winner selection must be advertised");
    assert.match(gateTool.description ?? "", /recomputes branch settlement/);
    for (const passportTool of [
      "company_passport_start",
      "company_passport_get",
      "company_passport_industry_packs",
      "company_passport_answer",
      "company_passport_prepare",
      "company_passport_commission",
    ]) {
      assert.ok(tools.tools.some((tool) => tool.name === passportTool), `${passportTool} must be advertised`);
    }
    const commissionTool = tools.tools.find((tool) => tool.name === "company_passport_commission");
    assert.match(commissionTool?.description ?? "", /exact stored and human-reviewed/);
    assert.match(commissionTool?.description ?? "", /never returned through MCP/);
  } finally {
    await client.close();
  }
});

test("broker-scoped MCP initialization advertises only the governed read surface", async () => {
  const allowed = [
    "company_os_health",
    "company_os_dashboard",
    "company_os_ps",
    "company_os_inspect",
    "company_os_timeline",
    "company_os_discover_tools",
    "company_os_describe_tool",
  ];
  const env = Object.fromEntries(
    Object.entries(process.env).filter((entry): entry is [string, string] => entry[1] !== undefined),
  );
  env.HSM_COMPANY_OS_MCP_TOOLS = allowed.join(",");
  const transport = new StdioClientTransport({
    command: process.execPath,
    args: [fileURLToPath(new URL("./entrypoint.js", import.meta.url))],
    env,
    stderr: "pipe",
  });
  const client = new Client({ name: "governed-scope-test", version: "1.0.0" });

  try {
    await client.connect(transport);
    const tools = await client.listTools();
    assert.deepEqual(
      tools.tools.map((tool) => tool.name).sort(),
      [...allowed].sort(),
    );
  } finally {
    await client.close();
  }
});

test("a governed sidecar records the exact MCP name before executing the handler", async () => {
  const root = mkdtempSync(join(tmpdir(), "company-os-mcp-sidecar-audit-"));
  const runId = "00000000-0000-4000-8000-000000000003";
  const auditPath = join(root, `${runId}.mcp.jsonl`);
  const env = Object.fromEntries(
    Object.entries(process.env).filter((entry): entry is [string, string] => entry[1] !== undefined),
  );
  Object.assign(env, {
    COMPANY_OS_BROKER_RUN_ID: runId,
    HSM_COMPANY_OS_API_BASE: "http://127.0.0.1:1",
    HSM_COMPANY_OS_MCP_AUDIT_PATH: auditPath,
    HSM_COMPANY_OS_MCP_AUDIT_REQUIRED: "1",
    HSM_COMPANY_OS_MCP_TOOLS: "company_os_health",
  });
  const transport = new StdioClientTransport({
    command: process.execPath,
    args: [fileURLToPath(new URL("./entrypoint.js", import.meta.url))],
    env,
    stderr: "pipe",
  });
  const client = new Client({ name: "governed-audit-test", version: "1.0.0" });

  try {
    await client.connect(transport);
    await client.callTool({ name: "company_os_health", arguments: {} });
    assert.equal(
      JSON.parse(readFileSync(auditPath, "utf8").trim()).tool,
      "company_os_health",
    );
  } finally {
    await client.close();
  }
});
