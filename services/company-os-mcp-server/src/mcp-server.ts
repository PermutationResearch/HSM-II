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
import { COMPANY_OS_MCP_OPERATING_CONTRACT } from "./operating-contract.js";
import { loadCompanyOsAuthFiles } from "./auth-files.js";
import {
  answerPassport,
  commissionPreparedPassportForHost,
  getPassport,
  listPassportIndustryPacks,
  preparePassportDraft,
  startPassport,
} from "./passport.js";

loadCompanyOsAuthFiles();

const server = new McpServer(
  {
    name: "company-os",
    version: "0.1.0",
  },
  { instructions: COMPANY_OS_MCP_OPERATING_CONTRACT },
);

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

tool(
  "company_passport_start",
  "Start a durable Company Passport session before a company exists. Conduct the interview conversationally, then save each reviewed answer with company_passport_answer.",
  { session: z.record(z.unknown()).optional() },
  (input) => startPassport(client, (input.session ?? {}) as JsonObject),
);

tool(
  "company_passport_get",
  "Re-read a durable Passport session, including its exact version and stored draft, before asking the next question or requesting commissioning approval.",
  { session_id: z.string().uuid() },
  (input) => getPassport(client, input.session_id),
);

tool(
  "company_passport_industry_packs",
  "List the server-authored industry packs available for a Company Passport interview.",
  {},
  () => listPassportIndustryPacks(client),
);

tool(
  "company_passport_answer",
  "Save the complete reviewed Passport session using optimistic versioning. Authority and change-set confirmations must reflect explicit human answers, never model inference.",
  {
    session_id: z.string().uuid(),
    version: z.number().int().min(1),
    session: z.record(z.unknown()),
  },
  (input) =>
    answerPassport(client, {
      session_id: input.session_id,
      version: input.version,
      session: input.session as JsonObject,
    }),
);

tool(
  "company_passport_prepare",
  "Generate and store the server-normalized Passport change set for human review. This does not commission a company or mint authority.",
  {
    session_id: z.string().uuid(),
    session_version: z.number().int().min(1),
    transcript: z.string().min(1).max(200_000),
    vertical_template: z.string().max(160).optional(),
    pack_contract_id: z.string().max(240).optional(),
    company_name: z.string().max(500).optional(),
  },
  (input) => preparePassportDraft(client, input),
);

tool(
  "company_passport_commission",
  "Commission only the exact stored and human-reviewed Passport draft/version into a scoped Claude Code or Codex host identity. Requires explicit human confirmation. Credentials are written to private local binding files and are never returned through MCP.",
  {
    host: z.enum(["claude", "codex"]),
    session_id: z.string().uuid(),
    session_version: z.number().int().min(1),
    slug: z.string().max(160).optional(),
    display_name: z.string().max(500).optional(),
    confirm,
  },
  async (input) => {
    const commissioned = await commissionPreparedPassportForHost(client, input);
    loadCompanyOsAuthFiles(process.env, { refreshHostBinding: true });
    client.reloadAuthFromEnv();
    return commissioned;
  },
);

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
  "List Company OS tasks with validated state/agent filters and bounded deterministic pagination.",
  {
    company_id: companyId,
    state: z.string().optional(),
    agent: z.string().optional(),
    limit: z.number().int().min(1).max(500).optional(),
    offset: z.number().int().min(0).max(100_000).optional(),
  },
  (input) => tools.company_os_list_tasks(input),
);

tool(
  "company_os_list_task_events",
  "List company-scoped immutable task events with monotonic catch-up pagination.",
  {
    company_id: companyId,
    task_id: z.string().uuid().describe("Task UUID."),
    after_seq: z.number().int().min(0).optional(),
    limit: z.number().int().min(1).max(2000).optional(),
  },
  (input) => tools.company_os_list_task_events(input),
);

tool(
  "company_os_list_agent_runs",
  "List Company OS agent runs, including native session, lease generation, heartbeat, expiry, and recovery count.",
  {
    company_id: companyId,
    task_id: z.string().uuid().optional(),
    status: z.string().optional(),
    limit: z.number().int().min(1).max(200).optional(),
    offset: z.number().int().min(0).max(100_000).optional(),
  },
  (input) => tools.company_os_list_agent_runs(input),
);

tool(
  "company_os_get_agent_run",
  "Get one Company OS agent run with lease/recovery projection and feedback timeline.",
  { company_id: companyId, run_id: z.string().uuid() },
  (input) => tools.company_os_get_agent_run(input),
);

tool(
  "company_os_projection_health",
  "Read durable Beads projection reconciliation health, revision, failure, and zero-drift evidence.",
  { company_id: companyId },
  (input) => tools.company_os_projection_health(input),
);

tool(
  "company_os_list_beads_projection_proofs",
  "Scan every company-scoped Bead-to-task link with exact canonical status, immutable evidence/source digests, freshness, and stable snapshot-bound keyset pagination. Follow next_cursor until complete=true.",
  {
    company_id: companyId,
    limit: z.number().int().min(1).max(500).optional(),
    cursor: z.string().min(1).max(2048).optional(),
  },
  (input) => tools.company_os_list_beads_projection_proofs(input),
);

tool(
  "company_os_list_beads_outbox",
  "List durable Company OS → Beads claim/close intents and their terminal settlement state.",
  {
    company_id: companyId,
    status: z.enum(["prepared", "executing", "applied", "reconciliation_required", "refused"]).optional(),
    operation: z.enum(["claim", "close"]).optional(),
    limit: z.number().int().min(1).max(100).optional(),
  },
  (input) => tools.company_os_list_beads_outbox(input),
);

tool(
  "company_os_get_beads_outbox_operation",
  "Read one durable Beads outbox operation with attempts, immutable results, and ordered lifecycle events.",
  { company_id: companyId, operation_id: z.string().uuid() },
  (input) => tools.company_os_get_beads_outbox_operation(input),
);

tool(
  "company_os_list_recovery_executions",
  "List durable approved-recovery executions with action, approval identity, lease generation, attempts, and terminal status.",
  {
    company_id: companyId,
    status: z.enum(["pending", "executing", "applied", "failed"]).optional(),
    proposal_task_id: z.string().uuid().optional(),
    limit: z.number().int().min(1).max(500).optional(),
    offset: z.number().int().min(0).max(100_000).optional(),
  },
  (input) => tools.company_os_list_recovery_executions(input),
);

tool(
  "company_os_upsert_customer",
  "Create or idempotently update a Gestion Velora customer/prospect by external_ref from an approved Voice Commander call handoff. Requires confirm=true in strict approval mode.",
  {
    company_id: companyId,
    external_ref: z.string().min(1).max(240).describe("Stable CRM identity key; required for idempotent upsert."),
    name: z.string().min(1).max(240),
    email: z.string().email().max(320).optional(),
    phone_e164: z.string().regex(/^\+[1-9]\d{6,14}$/).optional(),
    organization: z.string().max(240).optional(),
    segment: z.string().max(120).optional(),
    status: z.enum(["active", "prospect", "churned", "archived"]).optional(),
    properties: z.record(z.unknown()).optional().describe("Approved bounded CRM metadata only; raw transcripts, audio, and secrets are rejected."),
    confirm,
  },
  (input) =>
    tools.company_os_upsert_customer({
      ...input,
      properties: (input.properties ?? {}) as JsonObject,
    }),
);

tool(
  "company_os_create_customer_request",
  "Create or update an idempotent source=phone customer request from an approved call summary and evidence references. Requires confirm=true in strict approval mode.",
  {
    company_id: companyId,
    customer_id: z.string().uuid().optional(),
    source_ref: z.string().min(1).max(240).describe("Stable Voice Commander call/handoff ID used for deduplication."),
    title: z.string().min(1).max(500),
    summary: z.string().max(8_000).optional().describe("Operator-approved summary only, not a raw transcript."),
    request_type: z.enum(["bug", "feature", "feedback", "support", "sales", "risk", "other"]).optional(),
    priority: z.number().int().min(0).max(100).optional(),
    evidence_refs: z.array(z.string().min(1).max(500)).min(1).max(100),
    intake_meta: z.record(z.unknown()).optional().describe("Approved bounded intake metadata only; raw transcripts, audio, and secrets are rejected."),
    created_by: z.string().max(160).optional(),
    confirm,
  },
  (input) =>
    tools.company_os_create_customer_request({
      ...input,
      intake_meta: (input.intake_meta ?? {}) as JsonObject,
    }),
);

tool(
  "company_os_promote_customer_request_to_task",
  "Promote one customer request into the canonical Company OS task and flat Bead routing contract. Promotion is idempotent and requires confirm=true in strict approval mode.",
  {
    company_id: companyId,
    request_id: z.string().uuid(),
    owner_persona: z.string().max(160).optional(),
    priority: z.number().int().min(0).max(100).optional(),
    created_by: z.string().max(160).optional(),
    confirm,
  },
  (input) => tools.company_os_promote_customer_request_to_task(input),
);

tool(
  "company_os_ingest_email_operator_item",
  "Place a verified phone-call summary into the Gestion Velora email operator queue as pending_draft. This never sends email and requires confirm=true in strict approval mode.",
  {
    company_id: companyId,
    mailbox: z.string().min(1).max(320),
    from_address: z.string().email().max(320),
    subject: z.string().min(1).max(500),
    call_summary: z.string().min(1).max(8_000).describe("Operator-approved summary only, not a raw transcript."),
    connector_key: z.string().max(160).optional(),
    thread_id: z.string().max(500).optional(),
    message_id: z.string().max(500).optional(),
    metadata: z.record(z.unknown()).optional().describe("Approved bounded metadata only; raw transcripts, audio, and secrets are rejected."),
    confirm,
  },
  (input) =>
    tools.company_os_ingest_email_operator_item({
      ...input,
      metadata: (input.metadata ?? {}) as JsonObject,
    }),
);

tool(
  "company_os_propose_email_reply",
  "Add a suggested follow-up reply to an email operator item. The item remains pending_approval and requires a separate human verifier before send. Requires confirm=true in strict approval mode.",
  {
    item_id: z.string().uuid(),
    suggested_reply: z.string().min(1).max(20_000),
    agent_name: z.string().max(160).optional(),
    confirm,
  },
  (input) => tools.company_os_propose_email_reply(input),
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
