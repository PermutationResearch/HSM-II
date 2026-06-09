#!/usr/bin/env node

import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { z } from "zod";

import {
  ApprovalRequiredError,
  CompanyOsMcpApiError,
  CompanyOsMcpClient,
  createCompanyOsToolHandlers,
  type JsonObject,
} from "./client.js";

const server = new McpServer({
  name: "company-os",
  version: "0.1.0",
});

const client = new CompanyOsMcpClient();
const tools = createCompanyOsToolHandlers(client);

function result(value: unknown) {
  return {
    content: [
      {
        type: "text" as const,
        text: typeof value === "string" ? value : JSON.stringify(value, null, 2),
      },
    ],
  };
}

function errorResult(error: unknown) {
  const payload =
    error instanceof ApprovalRequiredError
      ? { error: "approval_required", message: error.message }
      : error instanceof CompanyOsMcpApiError
        ? { error: "company_os_api_error", status: error.status, message: error.message, body: error.body }
        : { error: "company_os_mcp_error", message: error instanceof Error ? error.message : String(error) };
  return {
    content: [{ type: "text" as const, text: JSON.stringify(payload, null, 2) }],
    isError: true,
  };
}

function tool<I extends z.ZodRawShape>(
  name: string,
  description: string,
  schema: I,
  handler: (input: any) => Promise<unknown> | unknown,
) {
  const callback = (async (input: unknown) => {
    try {
      return result(await handler(input));
    } catch (error) {
      return errorResult(error);
    }
  }) as never;
  server.tool(name, description, schema, callback);
}

const companyId = z
  .string()
  .optional()
  .describe("Company UUID. Defaults to HSM_COMPANY_ID when omitted.");
const confirm = z
  .boolean()
  .optional()
  .describe("Set true only after explicit operator approval for mutating or approval-sensitive calls.");

tool("company_os_health", "Check Company OS API and database health.", {}, () => tools.company_os_health());

tool("company_os_list_companies", "List Company OS companies visible to this API token.", {}, () =>
  tools.company_os_list_companies(),
);

tool(
  "company_os_get_company",
  "Get one Company OS workspace by company_id.",
  { company_id: companyId },
  (input) => tools.company_os_get_company(input),
);

tool(
  "company_os_dashboard",
  "Read the Company OS dashboard snapshot for a workspace.",
  { company_id: companyId },
  (input) => tools.company_os_dashboard(input),
);

tool(
  "company_os_list_tasks",
  "List Company OS tasks with optional state, agent, and limit filters.",
  {
    company_id: companyId,
    state: z.string().optional(),
    agent: z.string().optional(),
    limit: z.number().int().min(1).max(500).optional(),
  },
  (input) => tools.company_os_list_tasks(input),
);

tool(
  "company_os_list_task_events",
  "List immutable audit/task events for one task.",
  { task_id: z.string().describe("Task UUID.") },
  (input) => tools.company_os_list_task_events(input),
);

tool(
  "company_os_record_task_decision",
  "Record an operator policy decision for a task. Requires confirm=true in strict approval mode.",
  {
    task_id: z.string(),
    decision_mode: z.enum(["auto", "admin_required", "blocked"]),
    reason: z.string().optional(),
    actor: z.string().optional(),
    idempotency_key: z.string().optional(),
    confirm,
  },
  (input) => tools.company_os_record_task_decision(input),
);

tool(
  "company_os_set_task_requires_human",
  "Add or remove a task from the human review queue. Requires confirm=true in strict approval mode.",
  {
    task_id: z.string(),
    requires_human: z.boolean(),
    reason: z.string().optional(),
    actor: z.string().optional(),
    confirm,
  },
  (input) => tools.company_os_set_task_requires_human(input),
);

tool(
  "company_os_search_memory",
  "Search or list Company OS memory entries.",
  {
    company_id: companyId,
    q: z.string().optional(),
    scope: z.string().optional(),
    latest_only: z.boolean().optional(),
    artifact_type: z.string().optional(),
  },
  (input) => tools.company_os_search_memory(input),
);

tool(
  "company_os_append_memory",
  "Append a memory entry. Requires confirm=true in strict approval mode.",
  {
    company_id: companyId,
    title: z.string(),
    body: z.string(),
    scope: z.string().optional(),
    source: z.string().optional(),
    kind: z.string().optional(),
    tags: z.array(z.string()).optional(),
    confirm,
  },
  (input) => tools.company_os_append_memory(input),
);

tool(
  "company_os_discover_tools",
  "Discover Company OS tool-catalog tools. Use before company_os_describe_tool and company_os_call_tool.",
  {
    company_id: companyId,
    query: z.string(),
    limit: z.number().int().min(1).max(40).optional(),
  },
  (input) => tools.company_os_discover_tools(input),
);

tool(
  "company_os_describe_tool",
  "Describe a Company OS catalog tool. Must be called after discover and before call.",
  {
    company_id: companyId,
    tool_key: z.string(),
  },
  (input) => tools.company_os_describe_tool(input),
);

tool(
  "company_os_call_tool",
  "Call a Company OS catalog tool. Defaults to dry_run=true. Non-dry-run calls require confirm=true in strict approval mode.",
  {
    company_id: companyId,
    tool_key: z.string(),
    args: z.record(z.unknown()).optional(),
    discovered_tool_keys: z.array(z.string()),
    described_tool_key: z.string(),
    dry_run: z.boolean().optional(),
    simulate_pause: z.enum(["auth", "approval"]).optional(),
    confirm,
  },
  (input) =>
    tools.company_os_call_tool({
      ...input,
      args: (input.args ?? {}) as JsonObject,
    }),
);

tool(
  "company_os_resume_tool_execution",
  "Resume a paused Company OS tool execution after operator approval. Requires confirm=true in strict approval mode.",
  {
    company_id: companyId,
    execution_id: z.string(),
    actor: z.string().optional(),
    confirm,
  },
  (input) => tools.company_os_resume_tool_execution(input),
);

tool(
  "company_os_hitl_should_pause",
  "Ask the Company OS HITL scheduler whether an action should pause for a human.",
  {
    company_id: companyId,
    user_ref: z.string().optional(),
    action_kind: z.enum([
      "tool_execution",
      "memory_write",
      "agent_spawn",
      "external_api_call",
      "data_delete",
      "budget_commit",
      "role_change",
      "workflow_transition",
    ]),
    risk_score: z.number().min(0).max(1).optional(),
    context: z.record(z.unknown()).optional(),
  },
  (input) =>
    tools.company_os_hitl_should_pause({
      ...input,
      context: (input.context ?? {}) as JsonObject,
    }),
);

tool(
  "company_os_hitl_record_override",
  "Record a human override so Company OS can learn approval preferences. Requires confirm=true in strict approval mode.",
  {
    company_id: companyId,
    user_ref: z.string().optional(),
    action_kind: z.enum([
      "tool_execution",
      "memory_write",
      "agent_spawn",
      "external_api_call",
      "data_delete",
      "budget_commit",
      "role_change",
      "workflow_transition",
    ]),
    os_decision: z.enum(["proceed", "pause"]),
    human_override: z.enum(["confirmed", "blocked", "modified"]),
    context: z.record(z.unknown()).optional(),
    workflow_id: z.string().optional(),
    confirm,
  },
  (input) =>
    tools.company_os_hitl_record_override({
      ...input,
      context: (input.context ?? {}) as JsonObject,
    }),
);

tool(
  "company_os_hitl_preferences",
  "List HITL preferences for a company/user.",
  {
    company_id: companyId,
    user_ref: z.string().optional(),
  },
  (input) => tools.company_os_hitl_preferences(input),
);

tool(
  "company_os_list_run_events",
  "List typed action/events for an agent run.",
  {
    company_id: companyId,
    run_id: z.string(),
    after_seq: z.number().int().min(0).optional(),
    limit: z.number().int().min(1).max(2000).optional(),
  },
  (input) => tools.company_os_list_run_events(input),
);

const transport = new StdioServerTransport();
await server.connect(transport);
