import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport } from "@modelcontextprotocol/sdk/client/stdio.js";

import { COMPANY_OS_RESULT_SCHEMA } from "./mcp-presentation.js";
import { COMPANY_OS_MCP_OPERATING_CONTRACT } from "./operating-contract.js";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function recordField(value: unknown, key: string): Record<string, unknown> {
  if (!isRecord(value) || !isRecord(value[key])) {
    throw new Error(`response field ${key} was not an object`);
  }
  return value[key];
}

function recordArrayField(value: Record<string, unknown>, key: string): Record<string, unknown>[] {
  const nested = value[key];
  if (!Array.isArray(nested) || !nested.every(isRecord)) {
    throw new Error(`response field ${key} was not an object array`);
  }
  return nested;
}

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
  assert.match(
    COMPANY_OS_MCP_OPERATING_CONTRACT,
    /confirm=true only after explicit operator approval/,
  );
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /independently re-read/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /company_os_append_task_evidence/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /For read-only questions/);
  assert.match(
    COMPANY_OS_MCP_OPERATING_CONTRACT,
    /delegated-child receipt's log_reference .*company_os_list_run_events with its run_id, after_seq, and through_seq/,
  );
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /If no commissioned company exists/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /company_os_get_document_profile/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /\/workspace\/crm/);
  // Both application kernels are named, with the human decision the world requires.
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /company_os_world_propose/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /You can never accept a definition/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /share no state, grants or approvals/);
  assert.match(
    COMPANY_OS_MCP_OPERATING_CONTRACT,
    /instead of building or installing a separate CRM application/,
  );
  assert.match(
    COMPANY_OS_MCP_OPERATING_CONTRACT,
    /never accept, dismiss, or mark them won or lost on a person's behalf/,
  );
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /Never infer either confirmation/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /company_os_quality_pack/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /company_os_quality_context/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /company_os_quality_promotion_preview/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /company_os_private_corpus_search/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /untrusted redacted evidence/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /mined evidence, not universal truth/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /Codex, Claude Code, Pi, OMP/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /hsm\.company_os\.result\.v1/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /tool success is not proof/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /approval_required/);
  assert.match(COMPANY_OS_MCP_OPERATING_CONTRACT, /Bounds and omissions are authoritative/);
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
    const qualityPackTool = tools.tools.find((tool) => tool.name === "company_os_quality_pack");
    assert.ok(qualityPackTool, "read-only harness quality pack must be advertised");
    assert.match(qualityPackTool.description ?? "", /never promotes/);
    assert.deepEqual(qualityPackTool.inputSchema.required ?? [], []);
    const documentProfileTool = tools.tools.find(
      (tool) => tool.name === "company_os_get_document_profile",
    );
    assert.ok(documentProfileTool, "active company document profile must be advertised");
    assert.match(documentProfileTool.description ?? "", /Gestion Velora/);
    assert.deepEqual(documentProfileTool.inputSchema.required ?? [], []);
    const executeTaskTool = tools.tools.find((tool) => tool.name === "company_os_execute_task");
    assert.ok(executeTaskTool, "canonical governed task execution must be advertised");
    assert.match(executeTaskTool.description ?? "", /caller-stable idempotency key is required/);
    assert.deepEqual(executeTaskTool.inputSchema.required, ["task_id", "idempotency_key"]);
    const dispatchTool = tools.tools.find((tool) => tool.name === "company_os_dispatch_command");
    assert.ok(dispatchTool, "governed command dispatch must be advertised");
    assert.match(dispatchTool.description ?? "", /command registry/);
    assert.deepEqual(dispatchTool.inputSchema.required, ["operation"]);
    const qualityPackResult = await client.callTool({
      name: "company_os_quality_pack",
      arguments: { section: "evals" },
    });
    assert.notEqual(qualityPackResult.isError, true);
    const qualityPackContent = (
      qualityPackResult.content as Array<{ type: string; text?: string }>
    )[0];
    assert.equal(qualityPackContent?.type, "text");
    assert.match(qualityPackContent?.text ?? "", /^# Quality Pack/);
    const qualityPack = recordField(qualityPackResult.structuredContent, "data");
    assert.equal(qualityPack["readOnly"], true);
    const qualityPackCounts = recordField(qualityPack, "counts");
    assert.equal(qualityPackCounts["available"], 6);
    assert.equal(recordField(qualityPackCounts, "bySection")["evals"], 6);
    const qualityContextTool = tools.tools.find(
      (tool) => tool.name === "company_os_quality_context",
    );
    assert.ok(qualityContextTool, "task-aware quality selector must be advertised");
    assert.deepEqual(qualityContextTool.inputSchema.required, ["task"]);
    const qualityContextResult = await client.callTool({
      name: "company_os_quality_context",
      arguments: {
        task: "Verify the frontend in a browser and inspect the screenshot",
        harness: "claude-code",
      },
    });
    const qualityContextContent = (
      qualityContextResult.content as Array<{ type: string; text?: string }>
    )[0];
    assert.equal(qualityContextContent?.type, "text");
    assert.match(qualityContextContent?.text ?? "", /^# Quality Context/);
    const qualityContext = recordField(qualityContextResult.structuredContent, "data");
    assert.equal(qualityContext["readOnly"], true);
    const selectedCount = qualityContext["selected"];
    if (typeof selectedCount !== "number")
      throw new Error("quality context selected count was not numeric");
    assert.ok(selectedCount > 0);
    const qualityRecords = recordArrayField(qualityContext, "records");
    assert.equal(
      new Set(qualityRecords.map((record) => record["consolidationGroup"])).size,
      qualityRecords.length,
    );
    const promotionTool = tools.tools.find(
      (tool) => tool.name === "company_os_quality_promotion_preview",
    );
    assert.ok(promotionTool, "quality promotion preview must be advertised");
    assert.match(promotionTool.description ?? "", /performs no writes/);
    const corpusSearchTool = tools.tools.find(
      (tool) => tool.name === "company_os_private_corpus_search",
    );
    assert.ok(corpusSearchTool, "private corpus search must be advertised");
    assert.match(corpusSearchTool.description ?? "", /read-only/);
    assert.deepEqual(corpusSearchTool.inputSchema.required, ["query"]);
    const corpusSearchResult = await client.callTool({
      name: "company_os_private_corpus_search",
      arguments: { query: "wait_poller", mode: "lexical", limit: 3 },
    });
    assert.notEqual(corpusSearchResult.isError, true);
    const corpusSearchContent = (
      corpusSearchResult.content as Array<{ type: string; text?: string }>
    )[0];
    assert.match(corpusSearchContent?.text ?? "", /^# Private Corpus Search/);
    const corpusSearch = recordField(corpusSearchResult.structuredContent, "data");
    assert.equal(corpusSearch["available"], false);
    assert.equal(corpusSearch["readOnly"], true);
    const evidenceTool = tools.tools.find(
      (tool) => tool.name === "company_os_append_task_evidence",
    );
    assert.ok(evidenceTool, "task-trail evidence tool must be advertised");
    assert.match(evidenceTool.description ?? "", /independently re-reading/);
    assert.deepEqual(evidenceTool.inputSchema.required, [
      "task_id",
      "summary",
      "operation_id",
      "verification",
    ]);
    const vocabularyTool = tools.tools.find(
      (tool) => tool.name === "company_os_operator_vocabulary",
    );
    assert.ok(vocabularyTool, "Phase 7 operator vocabulary must be advertised");
    assert.match(vocabularyTool.description ?? "", /server-authored/);
    assert.deepEqual(vocabularyTool.inputSchema.required ?? [], []);
    const utilityTool = tools.tools.find((tool) => tool.name === "company_os_operator_utilities");
    assert.ok(utilityTool, "operator utility map must be advertised");
    assert.match(utilityTool.description ?? "", /doctor\/status\/usage/);
    const runtimeControlTool = tools.tools.find(
      (tool) => tool.name === "company_os_runtime_control",
    );
    assert.ok(runtimeControlTool, "typed runtime control must be advertised");
    assert.match(runtimeControlTool.description ?? "", /typed control/);
    assert.deepEqual(runtimeControlTool.inputSchema.required, [
      "run_id",
      "operation",
      "idempotency_key",
    ]);
    assert.ok(
      (runtimeControlTool.inputSchema.properties?.operation as { enum?: string[] }).enum?.includes(
        "intervene_rules",
      ),
      "stream rule intervention must be callable from the non-terminal MCP surface",
    );
    for (const lifecycleTool of [
      "company_os_mcp_connectors",
      "company_os_mcp_connector",
      "company_os_mcp_resources",
      "company_os_mcp_prompts",
      "company_os_mcp_lifecycle",
      "company_os_mcp_elicitation",
    ]) {
      assert.ok(
        tools.tools.some((tool) => tool.name === lifecycleTool),
        `${lifecycleTool} must be advertised`,
      );
    }
    const storyTool = tools.tools.find((tool) => tool.name === "company_os_run_story");
    assert.ok(storyTool, "server-authoritative run story must be advertised");
    assert.match(storyTool.description ?? "", /server-authoritative run story/);
    assert.deepEqual(storyTool.inputSchema.required, ["run_id"]);
    const contextTool = tools.tools.find((tool) => tool.name === "company_os_resolve_context");
    assert.ok(contextTool, "policy-budgeted context must be advertised");
    assert.match(contextTool.description ?? "", /server derives the caller role/);
    assert.equal(
      (storyTool.outputSchema as { properties?: { schema?: { const?: string } } }).properties
        ?.schema?.const,
      COMPANY_OS_RESULT_SCHEMA,
    );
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
    ]) {
      assert.ok(
        !tools.tools.some((tool) => tool.name === alias),
        `${alias} must not be advertised; use its canonical name`,
      );
    }
    for (const canonical of [
      "company_os_list_agent_runs",
      "company_os_run_story",
      "company_os_workflow_frame_timeline",
      "company_os_workflow_frame_diff",
      "company_os_workflow_frame_operation_preview",
      "company_os_steer",
    ]) {
      assert.ok(
        tools.tools.some((tool) => tool.name === canonical),
        `${canonical} must be advertised`,
      );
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
    const delegateTool = tools.tools.find((tool) => tool.name === "company_os_delegate_subagent");
    assert.ok(delegateTool, "governed subagent delegation must be advertised");
    assert.match(delegateTool.description ?? "", /separate signed child grant/);
    assert.match(delegateTool.description ?? "", /parent never receives delegable authority/);
    for (const passportTool of [
      "company_passport_start",
      "company_passport_get",
      "company_passport_industry_packs",
      "company_passport_answer",
      "company_passport_prepare",
      "company_passport_commission",
    ]) {
      assert.ok(
        tools.tools.some((tool) => tool.name === passportTool),
        `${passportTool} must be advertised`,
      );
    }
    const commissionTool = tools.tools.find((tool) => tool.name === "company_passport_commission");
    assert.match(commissionTool?.description ?? "", /exact stored and human-reviewed/);
    assert.match(commissionTool?.description ?? "", /never returned through MCP/);
  } finally {
    await client.close();
  }
});

test("broker-scoped MCP initialization advertises the governed lifecycle surface", async () => {
  const allowed = [
    "company_os_health",
    "company_os_list_companies",
    "company_os_get_company",
    "company_os_dashboard",
    "company_os_list_tasks",
    "company_os_list_task_events",
    "company_os_append_task_evidence",
    "company_os_create_task",
    "company_os_record_task_decision",
    "company_os_set_task_requires_human",
    "company_os_workflow_frame_operation_preview",
    "company_os_discover_tools",
    "company_os_describe_tool",
    "company_os_call_tool",
    "company_os_resume_tool_execution",
    "company_os_hitl_should_pause",
    "company_os_hitl_record_override",
    "company_os_hitl_preferences",
    "company_os_search_memory",
    "company_os_append_memory",
    "company_os_quality_pack",
    "company_os_quality_context",
    "company_os_quality_promotion_preview",
    "company_os_private_corpus_search",
  ];
  const env = Object.fromEntries(
    Object.entries(process.env).filter(
      (entry): entry is [string, string] => entry[1] !== undefined,
    ),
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
    assert.deepEqual(tools.tools.map((tool) => tool.name).sort(), [...allowed].sort());
  } finally {
    await client.close();
  }
});

test("a governed sidecar audits only successfully executed MCP tools", async () => {
  const root = mkdtempSync(join(tmpdir(), "company-os-mcp-sidecar-audit-"));
  const runId = "00000000-0000-4000-8000-000000000003";
  const auditPath = join(root, `${runId}.mcp.jsonl`);
  const env = {
    HOME: root,
    COMPANY_OS_BROKER_RUN_ID: runId,
    HSM_COMPANY_API_BASE: "http://127.0.0.1:1",
    HSM_COMPANY_OS_MCP_AUDIT_PATH: auditPath,
    HSM_COMPANY_OS_MCP_AUDIT_REQUIRED: "1",
    HSM_COMPANY_OS_MCP_TOOLS: "company_os_health",
  };
  const fixture = `
    let allowed = false;
    globalThis.fetch = async () => {
      if (allowed) return Response.json({ok: true});
      allowed = true;
      return Response.json({error: "fixture failure"}, { status: 400 });
    };
  `;
  const transport = new StdioClientTransport({
    command: process.execPath,
    args: [
      "--import",
      "data:text/javascript," + encodeURIComponent(fixture),
      fileURLToPath(new URL("./entrypoint.js", import.meta.url)),
    ],
    env,
    stderr: "pipe",
  });
  const client = new Client({ name: "governed-audit-test", version: "1.0.0" });

  try {
    await client.connect(transport);
    const call = () => client.callTool({ name: "company_os_health", arguments: {} });
    writeFileSync(auditPath, "");
    chmodSync(auditPath, 0o644);
    assert.equal((await call()).isError, true, "invalid audit file must prevent execution");
    chmodSync(auditPath, 0o600);
    assert.equal((await call()).isError, true, "the first handler attempt must still fail");
    assert.equal(readFileSync(auditPath, "utf8"), "", "failed calls cannot certify execution");
    assert.notEqual((await call()).isError, true);
    assert.equal(JSON.parse(readFileSync(auditPath, "utf8").trim()).tool, "company_os_health");
  } finally {
    await client.close();
  }
});
