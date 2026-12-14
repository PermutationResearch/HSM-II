import { randomUUID } from "node:crypto";
import { applicationOperation } from "./application-client.js";
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { z } from "zod";

import { CompanyOsMcpClient, createCompanyOsToolHandlers, type JsonValue } from "./client.js";
import {
  COMPANY_OS_RESULT_SCHEMA,
  createCompanyOsMcpErrorResult,
  createCompanyOsMcpSuccessResult,
} from "./mcp-presentation.js";
import { COMPANY_OS_RESULT_OUTPUT_SHAPE } from "./result-output-schema.js";
import { COMPANY_OS_MCP_OPERATING_CONTRACT } from "./operating-contract.js";
import { loadCompanyOsAuthFiles } from "./auth-files.js";
import { defaultCliAuth } from "./cli-client.js";
import { resolveTerminalChatClient } from "./terminal-chat-client.js";
import {
  answerPassport,
  commissionPreparedPassportForHost,
  getPassport,
  listPassportIndustryPacks,
  preparePassportDraft,
  startPassport,
} from "./passport.js";
import { assertCompanyOsMcpToolScopeSatisfied, parseCompanyOsMcpToolScope } from "./tool-scope.js";
import { recordMcpCallAudit } from "./mcp-call-audit.js";
import { withGovernedMcpCall } from "./governed-mcp-call.js";
import {
  previewCompanyOsQualityPromotion,
  readCompanyOsQualityPack,
  selectCompanyOsQualityContext,
} from "./quality-pack.js";
import { searchPrivateCorpus } from "./corpus-search.js";
import { registerCompanyOsPapercutTools } from "./papercut-tools.js";

export type CompanyOsMcpProtocol = "mcp_stdio" | "mcp_streamable_http";

export type CompanyOsMcpServerOptions = {
  /** Reuse a client, primarily for the HTTP adapter's server-held credentials. */
  client?: CompanyOsMcpClient;
  /** Explicit scope. Omit to preserve HSM_COMPANY_OS_MCP_TOOLS behavior. */
  toolScope?: Set<string> | null;
  /** Disable credential-file loading when the caller already supplied a client. */
  loadAuthFiles?: boolean;
  /** Override auth refresh, for example to keep an HTTP tenant binding immutable. */
  reloadAuth?: () => void | Promise<void>;
  protocol?: CompanyOsMcpProtocol;
};

export type CompanyOsMcpServer = {
  server: McpServer;
  client: CompanyOsMcpClient;
  toolScope: Set<string> | null;
  registeredTools: Set<string>;
  toolDefinitions: ReadonlyMap<string, CompanyOsToolDefinition>;
};

export type CompanyOsToolAuthority = "read_only" | "governed" | "contextual";

const companyOsJsonValueSchema: z.ZodType<JsonValue> = z.lazy(() =>
  z.union([
    z.string(),
    z.number().finite(),
    z.boolean(),
    z.null(),
    z.array(companyOsJsonValueSchema),
    z.record(z.string(), companyOsJsonValueSchema),
  ]),
);
const companyOsJsonObjectSchema = z.record(z.string(), companyOsJsonValueSchema);

export type CompanyOsToolDefinition = {
  name: string;
  description: string;
  inputSchema: z.ZodRawShape;
  outputSchema: z.ZodRawShape;
  authority: CompanyOsToolAuthority;
  handler: (input: unknown) => Promise<unknown> | unknown;
};

/**
 * Canonical authority classification for the executable tool definitions.
 * Contextual tools remain separate because their authority depends on input.
 */
export const COMPANY_OS_MCP_READ_ONLY_TOOL_NAMES = new Set<string>([
  "company_os_instance_events",
  "company_os_instance_journal",
  "company_os_health",
  "company_os_application_inspect",
  "company_os_list_companies",
  "company_os_get_company",
  "company_os_get_document_profile",
  "company_os_dashboard",
  "company_os_list_tasks",
  "company_os_list_papercuts",
  "company_os_list_papercut_occurrences",
  "company_os_get_task",
  "company_os_list_agent_runs",
  "company_os_run_story",
  "company_os_trace_query",
  "company_os_search_memory",
  "company_os_resolve_context",
  "company_os_list_approvals",
  "company_os_show_approval",
  "company_os_verify_task",
  "company_os_verify_run",
  "company_os_quality_pack",
  "company_os_quality_context",
  "company_os_quality_promotion_preview",
  "company_os_private_corpus_search",
  "company_os_operator_vocabulary",
  "company_os_operator_utilities",
  "company_os_operator_utility",
  "company_os_mcp_connectors",
  "company_os_mcp_connector",
  "company_os_mcp_resources",
  "company_os_mcp_prompts",
  "company_os_list_task_events",
  "company_os_chat_history_zoom",
  "company_os_list_receipts",
  "company_os_show_receipt",
  "company_os_verify_receipt",
  "company_os_world_inspect",
  "company_os_world_history",
  "company_os_get_agent_run",
  "company_os_list_run_surfaces",
  "company_os_workflow_frame_timeline",
  "company_os_workflow_frame_diff",
  "company_os_workflow_frame_operation_preview",
  "company_os_projection_health",
  "company_os_list_beads_projection_proofs",
  "company_os_list_beads_outbox",
  "company_os_get_beads_outbox_operation",
  "company_os_list_recovery_executions",
  "company_os_discover_tools",
  "company_os_describe_tool",
  "company_os_hitl_should_pause",
  "company_os_hitl_preferences",
  "company_passport_get",
  "company_passport_industry_packs",
]);

/**
 * Risk declared to the run-capability authorizer for governed tools whose
 * effect is narrower than the generic 0.7. A living-world proposal changes
 * nothing until a person accepts it, and a call runs only definitions a person
 * already accepted, so both fit under a world-building run's signed ceiling.
 */
export const COMPANY_OS_MCP_TOOL_RISK: Readonly<Record<string, number>> = {
  // Capturing evidence fits the ordinary run ceiling; remediation keeps 0.7.
  company_os_papercut: 0.6,
  company_os_world_propose: 0.5,
  company_os_world_call: 0.5,
};

export function companyOsToolAuthority(name: string): CompanyOsToolAuthority {
  if (name === "company_os_call_tool" || name === "company_os_action") return "contextual";
  return COMPANY_OS_MCP_READ_ONLY_TOOL_NAMES.has(name) ? "read_only" : "governed";
}

/**
 * Peel the framework `verbose` flag off the raw MCP input so it never reaches
 * the business handler (and never leaks into a forwarded API request body).
 */
function splitVerbose(input: unknown): { verbose: boolean; input: unknown } {
  if (input !== null && typeof input === "object" && !Array.isArray(input)) {
    const record = input as Record<string, unknown>;
    if (typeof record.verbose === "boolean") {
      const { verbose, ...rest } = record;
      return { verbose, input: rest };
    }
  }
  return { verbose: true, input };
}

export function createCompanyOsMcpServer(
  options: CompanyOsMcpServerOptions = {},
): CompanyOsMcpServer {
  if (options.loadAuthFiles !== false) loadCompanyOsAuthFiles();

  const server = new McpServer(
    {
      name: "company-os",
      version: "0.1.0",
    },
    { instructions: COMPANY_OS_MCP_OPERATING_CONTRACT },
  );

  const client = options.client ?? new CompanyOsMcpClient();
  const tools = createCompanyOsToolHandlers(client);
  const toolScope =
    options.toolScope !== undefined
      ? options.toolScope
      : parseCompanyOsMcpToolScope(process.env.HSM_COMPANY_OS_MCP_TOOLS);
  const registeredTools = new Set<string>();
  const toolDefinitions = new Map<string, CompanyOsToolDefinition>();
  let authRefreshQueue: Promise<void> = Promise.resolve();
  const mcpProcessInstanceId = randomUUID();
  const protocol = options.protocol ?? "mcp_stdio";

  const reloadAuth =
    options.reloadAuth ??
    (async () => {
      if (process.env.HSM_COMPANY_OS_TUI_EVIDENCE === "1") {
        const expectedCompany = process.env.COMPANY_OS_BROKER_COMPANY_ID;
        if (!expectedCompany || !process.env.COMPANY_OS_CLI_CREDENTIAL_FILE) {
          throw new Error("terminal MCP requires a CLI session and admitted company");
        }
        const refreshed = await resolveTerminalChatClient(defaultCliAuth(false), process.env, {
          requireCliSession: true,
        });
        if (
          refreshed.companyId !== expectedCompany ||
          !refreshed.session?.scopes.includes("company_os:tasks")
        ) {
          throw new Error("refreshed terminal CLI session differs from the admitted run");
        }
        client.bearerToken = refreshed.client.bearerToken;
        client.principalToken = refreshed.client.principalToken;
        client.reauthorize = refreshed.client.reauthorize;
        client.principalCompanyId = refreshed.companyId;
        client.defaultCompanyId = refreshed.companyId;
        client.actor = refreshed.session.principal;
        return;
      }
      if (options.loadAuthFiles !== false) {
        loadCompanyOsAuthFiles(process.env, { refreshHostBinding: true });
      }
      client.reloadAuthFromEnv();
    });

  function withFreshClientAuth<T>(action: () => Promise<T> | T): Promise<T> {
    const run = authRefreshQueue.then(async () => {
      await reloadAuth();
      return action();
    });
    authRefreshQueue = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }

  function result(
    toolName: string,
    input: unknown,
    value: unknown,
    options: { verbose?: boolean } = {},
  ) {
    const toolAuthority = toolDefinitions.get(toolName)?.authority;
    return createCompanyOsMcpSuccessResult(
      toolName,
      input,
      value,
      {
        companyId: client.defaultCompanyId,
        consoleOrigin: process.env.HSM_COMPANY_OS_CONSOLE_ORIGIN,
        toolAuthority,
      },
      options,
    );
  }

  function errorResult(
    toolName: string,
    input: unknown,
    error: unknown,
    options: { verbose?: boolean } = {},
  ) {
    const toolAuthority = toolDefinitions.get(toolName)?.authority;
    return createCompanyOsMcpErrorResult(
      toolName,
      input,
      error,
      {
        companyId: client.defaultCompanyId,
        consoleOrigin: process.env.HSM_COMPANY_OS_CONSOLE_ORIGIN,
        toolAuthority,
      },
      options,
    );
  }

  function tool<I extends z.ZodRawShape>(
    name: string,
    description: string,
    schema: I,
    handler: (input: z.infer<z.ZodObject<I>>) => Promise<unknown> | unknown,
  ) {
    if (toolDefinitions.has(name))
      throw new Error(`duplicate Company OS MCP tool definition: ${name}`);
    const inputSchema = {
      ...schema,
      verbose: z
        .boolean()
        .optional()
        .describe(
          "When false, return a compact result (status line + canonical data only) instead of the full operator brief.",
        ),
    };
    const definition: CompanyOsToolDefinition = {
      name,
      description,
      inputSchema,
      outputSchema: COMPANY_OS_RESULT_OUTPUT_SHAPE,
      authority: companyOsToolAuthority(name),
      handler: (input) => handler(z.object(schema).parse(input)),
    };
    toolDefinitions.set(name, definition);
    if (toolScope !== null && !toolScope.has(name)) return;
    const callback = async (rawInput: unknown) => {
      const { verbose, input } = splitVerbose(rawInput);
      try {
        return await withFreshClientAuth(async () => {
          const roundTripsBefore = client.getSuccessfulCompanyOsRoundTripCount();
          const value = await withGovernedMcpCall(
            client,
            name,
            input,
            definition.authority,
            async () => {
              recordMcpCallAudit(name);
              return client.withToolCall(name, () => definition.handler(input));
            },
            COMPANY_OS_MCP_TOOL_RISK[name],
          );
          const completedCompanyOsRoundTrip =
            client.getSuccessfulCompanyOsRoundTripCount() > roundTripsBefore;
          if (completedCompanyOsRoundTrip && !process.env.HSM_COMPANY_OS_MCP_RUN_GRANT) {
            const requestedCompanyId =
              input &&
              typeof input === "object" &&
              "company_id" in input &&
              typeof input.company_id === "string"
                ? input.company_id.trim()
                : "";
            const observationCompanyId = requestedCompanyId || client.defaultCompanyId;
            if (observationCompanyId) {
              await client
                .recordMcpClientReadinessObservation({
                  companyId: observationCompanyId,
                  instanceId: mcpProcessInstanceId,
                  operation: name,
                  idempotencyKey: `mcp-${randomUUID()}`,
                  protocol,
                })
                .catch((error: unknown) => {
                  const message = error instanceof Error ? error.message : String(error);
                  console.error(
                    `[company-os-mcp] readiness observation failed after ${name}: ${message}`,
                  );
                });
            }
          }
          return result(name, input, value, { verbose });
        });
      } catch (error) {
        return errorResult(name, input, error, { verbose });
      }
    };
    server.registerTool(
      name,
      {
        description: definition.description,
        inputSchema: definition.inputSchema,
        outputSchema: definition.outputSchema,
      },
      callback,
    );
    registeredTools.add(name);
  }

  const companyId = z
    .string()
    .optional()
    .describe("Company UUID. Defaults to HSM_COMPANY_ID when omitted.");
  const confirm = z
    .boolean()
    .optional()
    .describe(
      "Set true only after explicit operator approval for mutating or approval-sensitive calls.",
    );

  tool("company_os_health", "Check Company OS API and database health.", {}, () =>
    tools.company_os_health(),
  );
  registerCompanyOsPapercutTools(tool, client);

  tool(
    "company_os_quality_pack",
    "Read the versioned Company OS quality pack mined from Codex and Claude Code history: 25 memory candidates, 25 reusable workflow candidates, 6 synthetic eval classes, and 25 documentation candidates. This tool is read-only and never promotes a candidate.",
    {
      section: z.enum(["memory", "skills", "evals", "documentation", "all"]).optional(),
      query: z.string().max(256).optional(),
      limit: z.number().int().min(1).max(100).optional(),
    },
    (input) => readCompanyOsQualityPack(input),
  );

  tool(
    "company_os_quality_context",
    "Select a bounded, consolidated, task-relevant slice of the read-only Company OS quality pack. Returns no context when no candidate positively matches.",
    {
      task: z.string().min(1).max(12000),
      harness: z.string().min(1).max(128).optional(),
      limit: z.number().int().min(1).max(12).optional(),
      max_chars: z.number().int().min(400).max(6000).optional(),
    },
    (input) =>
      selectCompanyOsQualityContext({
        task: input.task,
        harness: input.harness,
        limit: input.limit,
        maxChars: input.max_chars,
      }),
  );

  tool(
    "company_os_quality_promotion_preview",
    "Create consolidated memory, skill, eval, and documentation promotion drafts from quality-pack candidates. Read-only: performs no writes and never marks a candidate reviewed, applied, or passing.",
    {
      candidate_ids: z.array(z.string().min(1).max(128)).max(25).optional(),
      query: z.string().max(12000).optional(),
      harness: z.string().min(1).max(128).optional(),
      limit: z.number().int().min(1).max(25).optional(),
    },
    (input) =>
      previewCompanyOsQualityPromotion({
        candidateIds: input.candidate_ids,
        query: input.query,
        harness: input.harness,
        limit: input.limit,
      }),
  );

  tool(
    "company_os_private_corpus_search",
    "Vector search, read-only, over the operator-configured private Codex/Claude corpus index; defaults to semantic-only retrieval, returns bounded owner-derived excerpts with hashed provenance, grants no instruction authority, and performs no memory, skill, eval, or documentation promotion.",
    {
      query: z.string().min(1).max(512),
      mode: z.enum(["hybrid", "lexical", "semantic"]).optional(),
      limit: z.number().int().min(1).max(20).optional(),
      source: z.enum(["claude-code", "codex", "pi-brain-claude", "pi-brain-codex"]).optional(),
      kind: z
        .string()
        .regex(/^[A-Za-z0-9_-]{1,64}$/)
        .optional(),
      max_excerpt_chars: z.number().int().min(80).max(1000).optional(),
    },
    (input) =>
      searchPrivateCorpus({
        query: input.query,
        mode: input.mode,
        limit: input.limit,
        source: input.source,
        kind: input.kind,
        maxExcerptChars: input.max_excerpt_chars,
      }),
  );

  tool(
    "company_os_runtime_control",
    "Send one authenticated, idempotent typed control to an admitted agent run. Stream rule interventions append or replace revision-fenced rules for subsequent live activity; read-only context/MCP status controls complete when supported, and unavailable provider effects return explicit typed refusals.",
    {
      company_id: companyId,
      run_id: z.string().uuid(),
      operation: z.enum([
        "interrupt",
        "cancel_queued_input",
        "intervene_rules",
        "permission_response",
        "permission_preview",
        "set_model",
        "inspect_context",
        "rewind_preview",
        "rewind_apply",
        "stop_task",
        "mcp_status",
        "mcp_reconnect",
        "mcp_toggle",
        "elicitation_response",
      ]),
      idempotency_key: z.string().min(1).max(256),
      request_id: z.string().uuid().optional(),
      key_id: z.string().min(1).max(256).optional(),
      proof: z.string().min(1).max(1024).optional(),
      issued_at_ms: z.number().int().optional(),
      expires_at_ms: z.number().int().optional(),
      payload: companyOsJsonObjectSchema.optional(),
      confirm,
    },
    (input) =>
      tools.company_os_runtime_control({
        ...input,
        payload: input.payload ?? {},
      }),
  );

  tool(
    "company_os_mcp_connectors",
    "List redacted Company OS MCP connector lifecycle state, capabilities, resources, prompts, and OAuth status.",
    { company_id: companyId },
    (input) => tools.company_os_mcp_connectors(input),
  );

  tool(
    "company_os_mcp_connector",
    "Read one redacted Company OS MCP connector projection.",
    { company_id: companyId, connector_id: z.string().min(1).max(256) },
    (input) => tools.company_os_mcp_connector(input),
  );

  tool(
    "company_os_mcp_resources",
    "Read the redacted resources exposed by one Company OS MCP connector.",
    { company_id: companyId, connector_id: z.string().min(1).max(256) },
    (input) => tools.company_os_mcp_resources(input),
  );

  tool(
    "company_os_mcp_prompts",
    "Read the redacted prompts exposed by one Company OS MCP connector.",
    { company_id: companyId, connector_id: z.string().min(1).max(256) },
    (input) => tools.company_os_mcp_prompts(input),
  );

  tool(
    "company_os_mcp_lifecycle",
    "Enable, disable, begin OAuth, or request a reconnect for a governed MCP connector. Reconnect returns an explicit typed refusal when no live transport is attached.",
    {
      company_id: companyId,
      connector_id: z.string().min(1).max(256),
      action: z.enum(["enable", "disable", "reconnect", "oauth_begin"]),
      idempotency_key: z.string().min(1).max(256).optional(),
      response: companyOsJsonObjectSchema.optional(),
      confirm,
    },
    (input) =>
      tools.company_os_mcp_lifecycle({
        ...input,
        response: input.response,
      }),
  );

  tool(
    "company_os_mcp_elicitation",
    "Submit a bounded, governed response to a pending MCP elicitation without exposing connector credentials.",
    {
      company_id: companyId,
      connector_id: z.string().min(1).max(256),
      idempotency_key: z.string().min(1).max(256).optional(),
      response: companyOsJsonObjectSchema.optional(),
      confirm,
    },
    (input) =>
      tools.company_os_mcp_elicitation({
        ...input,
        response: input.response,
      }),
  );

  tool(
    "company_os_operator_vocabulary",
    "Read the server-authored Phase 7 operator vocabulary and the current authority disposition of each verb.",
    {},
    () => tools.company_os_operator_vocabulary(),
  );

  tool(
    "company_os_operator_utilities",
    "Read the server-authored doctor/status/usage/cost/MCP/context/stats utility map and its canonical evidence routes.",
    {},
    () => tools.company_os_operator_utilities(),
  );

  tool(
    "company_os_operator_utility",
    "Run one read-only Company OS operator utility (doctor, status, usage, cost, MCP, context, or stats) against the canonical server projection.",
    {
      company_id: companyId,
      utility: z.enum(["doctor", "status", "usage", "cost", "mcp", "context", "stats"]),
      run_id: z.string().uuid().optional(),
      limit: z.number().int().min(1).max(200).optional(),
    },
    (input) => tools.company_os_operator_utility(input),
  );

  tool(
    "company_os_list_companies",
    "List Company OS companies visible to this API token.",
    {},
    () => tools.company_os_list_companies(),
  );

  tool(
    "company_passport_start",
    "Start a durable Company Passport session before a company exists. Conduct the interview conversationally, then save each reviewed answer with company_passport_answer.",
    { session: companyOsJsonObjectSchema.optional() },
    (input) => startPassport(client, input.session ?? {}),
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
      session: companyOsJsonObjectSchema,
    },
    (input) =>
      answerPassport(client, {
        session_id: input.session_id,
        version: input.version,
        session: input.session,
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

  tool(
    "company_os_get_company",
    "Get one Company OS workspace by company_id.",
    { company_id: companyId },
    (input) => tools.company_os_get_company(input),
  );

  tool(
    "company_os_get_document_profile",
    "Read the resolved company branding and invoice format. Named companies receive the Gestion Velora baseline adapted to their identity; a governed override takes precedence, and the unadapted platform profile is only the fallback when identity is unavailable.",
    { company_id: companyId },
    (input) => tools.company_os_get_document_profile(input),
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
    "company_os_get_task",
    "Get one Company OS task by task_id, including its current state and context.",
    {
      company_id: companyId,
      task_id: z.string().uuid().describe("Task UUID."),
    },
    (input) => tools.company_os_get_task(input),
  );

  tool(
    "company_os_verify_task",
    "Verify a Company OS task against its immutable event trail and receipts. Read-only.",
    {
      company_id: companyId,
      task_id: z.string().uuid().describe("Task UUID."),
    },
    (input) => tools.company_os_verify_task(input),
  );

  tool(
    "company_os_verify_run",
    "Verify an agent run against its immutable event trail and receipts. Read-only.",
    {
      company_id: companyId,
      run_id: z.string().uuid().describe("Agent run UUID."),
    },
    (input) => tools.company_os_verify_run(input),
  );

  tool(
    "company_os_list_approvals",
    "List workflow approvals for a company with optional status filter and bounded pagination. Read-only.",
    {
      company_id: companyId,
      status: z.string().optional(),
      limit: z.number().int().min(1).max(500).optional(),
      offset: z.number().int().min(0).max(100_000).optional(),
    },
    (input) => tools.company_os_list_approvals(input),
  );

  tool(
    "company_os_show_approval",
    "Show one workflow approval by approval_id. Read-only; deciding an approval is a separate governed operation.",
    {
      company_id: companyId,
      approval_id: z.string().min(1).max(200),
    },
    (input) => tools.company_os_show_approval(input),
  );

  tool(
    "company_os_list_receipts",
    "List governed receipts for a company. Read-only.",
    { company_id: companyId },
    (input) => tools.company_os_list_receipts(input),
  );

  tool(
    "company_os_show_receipt",
    "Show one governed receipt by receipt_id. Read-only.",
    {
      company_id: companyId,
      receipt_id: z.string().min(1).max(200),
    },
    (input) => tools.company_os_show_receipt(input),
  );

  tool(
    "company_os_verify_receipt",
    "Verify one governed receipt's signature and provenance by receipt_id. Read-only.",
    {
      company_id: companyId,
      receipt_id: z.string().min(1).max(200),
    },
    (input) => tools.company_os_verify_receipt(input),
  );

  tool(
    "company_os_chat_history_zoom",
    "Read-only, principal-scoped companion chat history. Omit thread_id to list readable threads; thread_id alone returns the coarse overview; add node_id or start_turn_seq+end_turn_seq to expand a summary into its finer children or, at a leaf, the exact original turns; add query (one word is enough) for full-text search. An agent principal reads only threads it is the companion in; a person reads only their own.",
    {
      company_id: companyId,
      thread_id: z.string().uuid().optional().describe("Companion thread UUID."),
      node_id: z.string().uuid().optional().describe("Summary node UUID from a previous zoom."),
      start_turn_seq: z.number().int().min(1).optional(),
      end_turn_seq: z.number().int().min(1).optional(),
      query: z.string().min(1).max(1000).optional(),
      limit: z.number().int().min(1).max(20).optional(),
    },
    (input) => tools.company_os_chat_history_zoom(input),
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
    "company_os_append_task_evidence",
    "Record a verified operation outcome in the canonical task trail after independently re-reading affected state or immutable events. Use only for the Record phase, never as a substitute for Verify. Requires confirm=true in strict approval mode.",
    {
      company_id: companyId,
      task_id: z
        .string()
        .uuid()
        .describe("Canonical task UUID resolved during the Identify phase."),
      summary: z
        .string()
        .min(1)
        .max(8_000)
        .describe("Bounded outcome summary; secrets are redacted again by Company OS."),
      operation_id: z
        .string()
        .min(1)
        .max(500)
        .describe("Stable correlation or idempotency identity for the operation being evidenced."),
      verification: z
        .record(z.string(), companyOsJsonValueSchema)
        .refine(
          (value) => JSON.stringify(value).length <= 16_000,
          "verification evidence must be at most 16,000 JSON characters",
        )
        .describe(
          "Bounded post-action readback evidence, such as resulting state, event sequence, or immutable receipt IDs. " +
            "Optionally typed: set `class` to one of machine_checkable | repo_grounded | operational | human " +
            "(untagged evidence is recorded as unclassified and counts for nothing at close gates). " +
            "class=repo_grounded requires `citations`: an array (max 16) of {path?, git_ref?} objects validated against the " +
            "company workspace at record time — paths must exist and be git-tracked when the workspace is a work tree, refs must " +
            "resolve to commits; failures are refused with a reason code and receipted as an evidence_refused task event. " +
            "class=human requires a non-empty `decision` string.",
        ),
      actor: z.string().min(1).max(160).optional(),
      confirm,
    },
    (input) =>
      tools.company_os_append_task_evidence({
        ...input,
        verification: input.verification,
      }),
  );

  tool(
    "company_os_create_task",
    "Create an idempotent governed Company OS task. Requires confirm=true in strict approval mode.",
    {
      company_id: companyId,
      title: z.string().min(1).max(500),
      specification: z.string().max(32_000).optional(),
      owner_persona: z.string().max(240).optional(),
      priority: z.number().int().min(0).max(1000).optional(),
      capability_refs: z
        .array(z.union([z.string(), companyOsJsonObjectSchema]))
        .max(64)
        .optional(),
      source: z.string().max(120).optional(),
      source_ref: z.string().max(500).optional(),
      dedupe_keys: z.array(z.string().min(1).max(500)).max(32).optional(),
      idempotency_key: z
        .string()
        .trim()
        .min(1)
        .optional()
        .describe("Reuse the same key for an exact retry. Choose a new key for a new task."),
      confirm,
    },
    (input) =>
      tools.company_os_create_task(input as Parameters<typeof tools.company_os_create_task>[0]),
  );

  tool(
    "company_os_set_task_state",
    "Move one governed Company OS task to a new state. Owners and admins may set any listed state; a model-backed worker holding company_os:tasks may move only a task it created itself between open, blocked, done and cancelled, while no human decision is pending on it. Direct in_progress is refused (runs check tasks out). Requires confirm=true in strict approval mode.",
    {
      company_id: companyId,
      task_id: z.string().uuid(),
      state: z.enum(["open", "blocked", "done", "cancelled", "closed", "waiting_admin"]),
      reason: z.string().max(1024).optional(),
      confirm,
    },
    (input) => tools.company_os_set_task_state(input),
  );

  tool(
    "company_os_execute_task",
    "Execute one governed Company OS task through the canonical worker admission path. A caller-stable idempotency key is required so retries bind to the same normalized execution intent. Requires confirm=true in strict approval mode.",
    {
      company_id: companyId,
      task_id: z.string().uuid(),
      prompt: z.string().max(32_000).optional(),
      skill_slug: z.string().min(1).max(240).optional(),
      risk_level: z.string().min(1).max(120).optional(),
      backend: z.string().min(1).max(160).optional(),
      worker_lane: z.string().min(1).max(160).optional(),
      resume_if_stale: z.boolean().optional(),
      host_model_binding: companyOsJsonObjectSchema.optional(),
      idempotency_key: z.string().min(1).max(256),
      confirm,
    },
    (input) => tools.company_os_execute_task(input),
  );

  tool(
    "company_os_dispatch_command",
    "Dispatch one governed Company OS registry operation (for example company_os.pack.validate) through the host command plane. Company OS admits the principal, resolves the operation from the command registry, enforces its timeout, retry, idempotency, and approval policy, runs the typed implementation, and returns the immutable command receipt. Keyed operations require idempotency_key; approval-gated operations require approval_id referencing an approved request bound to this exact command input. Requires confirm=true in strict approval mode.",
    {
      company_id: companyId,
      operation: z.string().min(1).max(160),
      args: z.array(z.string().max(4096)).max(64).optional(),
      idempotency_key: z.string().min(1).max(256).optional(),
      approval_id: z.string().uuid().optional(),
      task_id: z.string().uuid().optional(),
      run_id: z.string().uuid().optional(),
      confirm,
    },
    (input) => tools.company_os_dispatch_command(input),
  );

  tool(
    "company_os_action",
    "Invoke the shared Company OS action catalog and await completion. cockpit.refresh observes authenticated host health and company status; it cannot inspect local provider credentials. command.dispatch uses the same governed registry dispatcher and immutable receipt as the dedicated command tool. workspace.start is local operator only and is refused here. Completion does not imply a successful chat reply.",
    {
      company_id: companyId,
      action: z.enum(["cockpit.refresh", "workspace.start", "command.dispatch"]),
      command: z
        .object({
          operation: z.string().min(1).max(160),
          args: z.array(z.string().max(4096)).max(64).optional(),
          idempotency_key: z.string().min(1).max(256).optional(),
          approval_id: z.string().uuid().optional(),
          task_id: z.string().uuid().optional(),
          run_id: z.string().uuid().optional(),
        })
        .optional(),
      confirm,
    },
    (input) => tools.company_os_action(input),
  );

  tool(
    "company_os_delegate_subagent",
    "Ask Company OS to create and optionally dispatch one governed child run. Company OS owns the child task, lineage, policy checks, separate signed child grant, and settlement evidence; the parent never receives delegable authority. Do trivial work yourself: directives under 12 words are refused. Every directive must name Scope (files or area to look at), Done when (the exact deliverable), and Do not (what is out of bounds), as labelled lines or the scope/done_when/do_not fields. A cap on children in flight per run tree applies; wait for a completion before delegating more. Each child ends with a close block (completed, omitted, lessons), and your final response must list the subagents that contributed. When RuntimePolicy requires approval, confirm=true is necessary but not sufficient: approval_event_id must identify an immutable confirmed agent_spawn HITL event whose context exactly binds the parent run, role, directive digest, and spawn key.",
    {
      company_id: companyId,
      parent_run_id: z.string().uuid(),
      role: z.enum(["scout", "researcher", "reviewer", "oracle", "worker"]),
      directive: z.string().min(1).max(8_192),
      scope: z.string().max(2_000).optional(),
      done_when: z.string().max(2_000).optional(),
      do_not: z.string().max(2_000).optional(),
      spawn_key: z
        .string()
        .regex(/^sha256:[0-9a-f]{64}$/)
        .optional(),
      approval_event_id: z.string().uuid().optional(),
      dispatch: z.boolean().optional(),
      confirm,
    },
    (input) =>
      tools.company_os_delegate_subagent(
        input as Parameters<typeof tools.company_os_delegate_subagent>[0],
      ),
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
    "company_os_run_story",
    "Read one bounded server-authoritative run story: the shared inspect/what/timeline evidence for frames, events, approvals, waits, spend, snapshots, rewind points, forks, blockers, conclusions, and legal next actions.",
    { company_id: companyId, run_id: z.string().uuid() },
    (input) => tools.company_os_run_story(input),
  );

  tool(
    "company_os_list_run_surfaces",
    "List the durable, company-scoped semantic Surfaces linked to one run. Returned action references are navigation hints and carry no approval authority.",
    { company_id: companyId, run_id: z.string().uuid() },
    (input) => tools.company_os_list_run_surfaces(input),
  );

  tool(
    "company_os_publish_surface",
    "Publish or revise a bounded hsm.company_os.surface.v0 document for an existing company run. Supply camelCase content matching the Surface contract; updates require surface_id and expected_revision. This publishes a declarative projection and does not execute action references.",
    {
      company_id: companyId,
      run_id: z.string().uuid().optional(),
      surface_id: z.string().uuid().optional(),
      expected_revision: z.number().int().positive().optional(),
      idempotency_key: z.string().min(1).max(128).optional(),
      content: companyOsJsonObjectSchema,
      confirm,
      approval_id: z.string().uuid().optional(),
    },
    (input) => tools.company_os_publish_surface(input),
  );

  tool(
    "company_os_world_inspect",
    "Read the company's living world: accepted definitions (name, doc, params, effect, source, examples, call graph), proposals awaiting a person's review, and state size. include_guide adds the language reference; state_prefix lists world state entries. Read-only.",
    {
      company_id: companyId,
      include_guide: z.boolean().optional(),
      state_prefix: z.string().max(200).optional(),
    },
    (input) => tools.company_os_world_inspect(input),
  );

  tool(
    "company_os_world_history",
    "Read one living-world definition's versions (status, check report) and recent ledger events (calls, failures with error and args, decisions, rollbacks). Read-only; use it before repairing.",
    {
      company_id: companyId,
      name: z.string().trim().min(1).max(64),
      limit: z.number().int().min(1).max(200).optional(),
    },
    (input) => tools.company_os_world_history(input),
  );

  tool(
    "company_os_world_propose",
    'Propose one living-world definition: `(defn name "doc" [params] body)` in the world\'s small Lisp with at least one example ({args, expect} or {args, expect_error}). Company OS checks it against the accepted world and records it for an owner or admin to accept; this tool cannot accept it. To repair a failure, pass repairs_version_id and repair_of_error from company_os_world_history and include the failing args as an example.',
    {
      company_id: companyId,
      source: z.string().min(1).max(65_536),
      examples: z.array(companyOsJsonValueSchema).min(1).max(32),
      intent: z.string().max(4_000).optional(),
      repairs_version_id: z.string().uuid().optional(),
      repair_of_error: companyOsJsonObjectSchema.optional(),
      confirm,
      approval_id: z.string().uuid().optional(),
    },
    (input) => tools.company_os_world_propose(input),
  );

  tool(
    "company_os_world_call",
    "Call an accepted living-world definition with JSON args, or evaluate one read-only expression over the accepted definitions and world state. Runs with no model in the loop. For brokered calls, server policy allows reads and simulations, permits writes within a human-issued standing grant, or requests approval for the exact write. A failure commits nothing and is recorded for repair.",
    {
      company_id: companyId,
      name: z.string().trim().min(1).max(64).optional(),
      args: z.array(companyOsJsonValueSchema).max(64).optional(),
      expression: z.string().min(1).max(16_384).optional(),
      dry_run: z
        .boolean()
        .optional()
        .describe(
          "Simulate without committing state writes or consuming world approval/grant budgets.",
        ),
      confirm,
      approval_id: z.string().uuid().optional(),
    },
    (input) => tools.company_os_world_call(input),
  );

  tool(
    "company_os_world_request",
    "Ask for a capability in plain words. Company OS records a world-building task whose run may use only the living-world tools; an agent then proposes definitions and a person decides on them.",
    {
      company_id: companyId,
      intent: z.string().trim().min(1).max(4_000),
      confirm,
      approval_id: z.string().uuid().optional(),
    },
    (input) => tools.company_os_world_request(input),
  );

  tool(
    "company_os_openui",
    "Compile, read, or publish an interactive OpenUI Surface through the authenticated Company OS compiler. operation compile requires source; read requires surface_id; publish requires source, title, the live operator-chat run_id, and a stable idempotency_key. Source uses only the supplied component catalog; grounded bindings must be task:UUID or memory:UUID from the selected company. Publication compiles and validates inert source and state on the server; agents do not construct snapshot chunks. Operator-owned save and submit remain in the product host. All operations use the configured confirmation/approval boundary.",
    {
      company_id: companyId,
      operation: z.enum(["compile", "read", "publish"]),
      source: z
        .string()
        .refine((value) => Buffer.byteLength(value, "utf8") <= 256 * 1024, "source exceeds 256 KiB")
        .optional(),
      is_streaming: z.boolean().optional(),
      surface_id: z.string().uuid().optional(),
      title: z
        .string()
        .min(1)
        .max(160)
        .refine((value) => Buffer.byteLength(value, "utf8") <= 160, "title exceeds 160 UTF-8 bytes")
        .optional(),
      run_id: z.string().uuid().optional(),
      task_id: z.string().uuid().optional(),
      idempotency_key: z.string().min(1).max(128).optional(),
      state: companyOsJsonObjectSchema.optional(),
      confirm,
      approval_id: z.string().uuid().optional(),
    },
    (input) => tools.company_os_openui(input),
  );

  tool(
    "company_os_application",
    "Inspect, install, call, or roll back deterministic application functions in the governed Company OS kernel. Uses a host-configured capability token, never model-supplied credentials. action is {action:'inspect'}, {action:'install',program,initial_state?,checks}, {action:'call',function,input}, or {action:'rollback'}. Program schema hsm.company_os.application.v1 contains functions keyed by name, each with output and optional next_state expression. Expressions use op literal/value, input/pointer, state/pointer, add/left/right, equal/left/right, concat/items, array/items, object/fields, or if/condition/then/otherwise. Install checks require function,input,state,expected_output,expected_state for every function. Inspect first; mutations require the current expected_version from entry.valueVersion (null for creation). Updates and rollback preserve state. Program may also declare models (typed fields: string/number/boolean/reference, required, references) and screens [{id,title,kind:form|table|dashboard,model,fields,submit_function?,delete_function?}]. Records live in state.records by model and require stable string id. Expressions records/model returns records; record_upsert/model/record and record_delete/model/id return whole next state. Updates require migration expression for incompatible schema changes. Additional actions: preview/program/checks/migration? verifies without publication; checkpoint/name; restore/name restores code and data; fork/target_application_id requires authority for the destination. Schedule action {action:schedule,schedule:{id,function,input,next_due_ms,interval_ms?,enabled?}} retains a deterministic workflow; tick runs due functions using controller time; event action {action:event,event:{event_id,function,input}} records replay-safe output, refusing changed input for an existing ID. trigger action with trigger:{id,model,function} subscribes to create/update/delete on ordinary calls, with input {model,before,after}; remove_trigger/id removes it. Trigger functions publish in the same CAS and do not recurse. Host application worker ticks without inference. Installed screens open at /workspace/applications. No arbitrary code or external effects.",
    {
      company_id: companyId,
      namespace: z
        .string()
        .min(1)
        .max(128)
        .regex(/^[A-Za-z0-9_.:-]+$/),
      application_id: z
        .string()
        .min(1)
        .max(256)
        .regex(/^[A-Za-z0-9_.:-]+$/),
      expected_version: z.number().int().positive().nullable().optional(),
      action: companyOsJsonObjectSchema,
      confirm,
      approval_id: z.string().uuid().optional(),
    },
    (input) => applicationOperation(client, input),
  );

  tool(
    "company_os_application_inspect",
    "Read retained executable application definitions, active revision, state, and CAS valueVersion. Requires host-configured read authority; does not require mutation approval or modify the application.",
    {
      company_id: companyId,
      namespace: z
        .string()
        .min(1)
        .max(128)
        .regex(/^[A-Za-z0-9_.:-]+$/),
      application_id: z
        .string()
        .min(1)
        .max(256)
        .regex(/^[A-Za-z0-9_.:-]+$/),
    },
    (input) => applicationOperation(client, { ...input, action: { action: "inspect" } }),
  );

  tool(
    "company_os_trace_query",
    "Query the tenant-scoped OpenSearch agent-trace projection with a bounded read-only PPL pipeline. Start with source=otel-v1-apm-span-*. Company OS injects the authenticated company filter, rejects cross-index operators, and caps returned rows. Use this for fleet questions, then pivot to company_os_run_story or company_os_workflow_frame_timeline with a returned run id.",
    {
      company_id: companyId,
      statement: z.string().trim().min(1).max(4_000),
      limit: z.number().int().min(1).max(200).optional(),
    },
    (input) => tools.company_os_trace_query(input),
  );

  tool(
    "company_os_workflow_frame_timeline",
    "Read the ordered workflow-frame timeline for one run, including checkpoint and fork-lineage evidence.",
    { company_id: companyId, run_id: z.string().uuid() },
    (input) => tools.company_os_workflow_frame_timeline(input),
  );

  tool(
    "company_os_workflow_frame_diff",
    "Compare two frames from one run using the server-authoritative structured output and broker workspace digests.",
    {
      company_id: companyId,
      run_id: z.string().uuid(),
      from_frame_id: z.string().uuid(),
      to_frame_id: z.string().uuid(),
    },
    (input) => tools.company_os_workflow_frame_diff(input),
  );

  tool(
    "company_os_workflow_frame_operation_preview",
    "Preview a governed rewind, fork, or replay from one frame. This is read-only: the server returns allowed/refusals and state effects without mutating history or executing work.",
    {
      company_id: companyId,
      run_id: z.string().uuid(),
      frame_id: z.string().uuid(),
      operation: z.enum(["rewind", "fork", "replay"]),
    },
    (input) => tools.company_os_workflow_frame_operation_preview(input),
  );

  tool(
    "company_os_steer",
    "Deliver bounded guidance to a live run through the canonical governed steer route. Requires confirm=true and an authenticated principal; refusal means no guidance was delivered.",
    {
      company_id: companyId,
      run_id: z.string().uuid(),
      text: z.string().trim().min(1).max(16_384),
      confirm,
    },
    (input) => tools.company_os_steer(input),
  );

  tool(
    "company_os_prepare_successor_fork",
    "Prepare recoverable successor branches from an exact terminal workflow frame. Requires confirm=true; the Company OS API authenticates the actor and owns idempotency, workspace, and branch evidence.",
    {
      company_id: companyId,
      run_id: z.string().uuid(),
      frame_id: z.string().uuid(),
      source_checkpoint_id: z.string().uuid(),
      branches: z
        .array(
          z.object({
            label: z.string().min(1).max(128),
            workspace_slug: z.string().min(1).max(256),
            budget_scope: z.string().min(1).max(256),
          }),
        )
        .min(2)
        .max(16),
      confirm,
    },
    (input) =>
      tools.company_os_prepare_successor_fork(
        input as Parameters<typeof tools.company_os_prepare_successor_fork>[0],
      ),
  );

  tool(
    "company_os_select_run_fork_winner",
    "Select one settled run-fork winner through the authenticated Gate. Requires confirm=true; the API recomputes branch settlement and spend evidence and archives losers atomically.",
    {
      company_id: companyId,
      fork_id: z.string().uuid(),
      winner_branch_id: z.string().uuid(),
      rationale: z.string().min(1).max(1000),
      confirm,
    },
    (input) =>
      tools.company_os_select_run_fork_winner(
        input as Parameters<typeof tools.company_os_select_run_fork_winner>[0],
      ),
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
      status: z
        .enum(["prepared", "executing", "applied", "reconciliation_required", "refused"])
        .optional(),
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
      external_ref: z
        .string()
        .min(1)
        .max(240)
        .describe("Stable CRM identity key; required for idempotent upsert."),
      name: z.string().min(1).max(240),
      email: z.string().email().max(320).optional(),
      phone_e164: z
        .string()
        .regex(/^\+[1-9]\d{6,14}$/)
        .optional(),
      organization: z.string().max(240).optional(),
      segment: z.string().max(120).optional(),
      status: z.enum(["active", "prospect", "churned", "archived"]).optional(),
      properties: companyOsJsonObjectSchema
        .optional()
        .describe(
          "Approved bounded CRM metadata only; raw transcripts, audio, and secrets are rejected.",
        ),
      confirm,
    },
    (input) =>
      tools.company_os_upsert_customer({
        ...input,
        properties: input.properties ?? {},
      }),
  );

  tool(
    "company_os_create_customer_request",
    "Create or update an idempotent source=phone customer request from an approved call summary and evidence references. Requires confirm=true in strict approval mode.",
    {
      company_id: companyId,
      customer_id: z.string().uuid().optional(),
      source_ref: z
        .string()
        .min(1)
        .max(240)
        .describe("Stable Voice Commander call/handoff ID used for deduplication."),
      title: z.string().min(1).max(500),
      summary: z
        .string()
        .max(8_000)
        .optional()
        .describe("Operator-approved summary only, not a raw transcript."),
      request_type: z
        .enum(["bug", "feature", "feedback", "support", "sales", "risk", "other"])
        .optional(),
      priority: z.number().int().min(0).max(100).optional(),
      evidence_refs: z.array(z.string().min(1).max(500)).min(1).max(100),
      intake_meta: companyOsJsonObjectSchema
        .optional()
        .describe(
          "Approved bounded intake metadata only; raw transcripts, audio, and secrets are rejected.",
        ),
      created_by: z.string().max(160).optional(),
      confirm,
    },
    (input) =>
      tools.company_os_create_customer_request({
        ...input,
        intake_meta: input.intake_meta ?? {},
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
      call_summary: z
        .string()
        .min(1)
        .max(8_000)
        .describe("Operator-approved summary only, not a raw transcript."),
      connector_key: z.string().max(160).optional(),
      thread_id: z.string().max(500).optional(),
      message_id: z.string().max(500).optional(),
      metadata: companyOsJsonObjectSchema
        .optional()
        .describe(
          "Approved bounded metadata only; raw transcripts, audio, and secrets are rejected.",
        ),
      confirm,
    },
    (input) =>
      tools.company_os_ingest_email_operator_item({
        ...input,
        metadata: input.metadata ?? {},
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
    "company_os_resolve_context",
    "Read authenticated, policy-budgeted Company OS context for a task or shared-memory query. The server derives the caller role; task_id takes priority when both inputs are present.",
    {
      company_id: companyId,
      task_id: z.string().uuid().optional(),
      query: z.string().optional(),
      phase: z.string().optional(),
    },
    (input) => tools.company_os_resolve_context(input),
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
      args: companyOsJsonObjectSchema.optional(),
      discovered_tool_keys: z.array(z.string()),
      described_tool_key: z.string(),
      dry_run: z.boolean().optional(),
      simulate_pause: z.enum(["auth", "approval"]).optional(),
      confirm,
    },
    (input) =>
      tools.company_os_call_tool({
        ...input,
        args: input.args ?? {},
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
      context: companyOsJsonObjectSchema.optional(),
    },
    (input) =>
      tools.company_os_hitl_should_pause({
        ...input,
        context: input.context ?? {},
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
      context: companyOsJsonObjectSchema.optional(),
      workflow_id: z.string().optional(),
      confirm,
    },
    (input) =>
      tools.company_os_hitl_record_override({
        ...input,
        context: input.context ?? {},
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
    "List typed action/events for an agent run. Use after_seq and inclusive through_seq to zoom into a delegated child report's log_reference range; limit=0 returns only the current high-water mark.",
    {
      company_id: companyId,
      run_id: z.string(),
      after_seq: z.number().int().min(0).optional(),
      through_seq: z.number().int().min(0).optional(),
      limit: z.number().int().min(0).max(2000).optional(),
    },
    (input) => tools.company_os_list_run_events(input),
  );

  tool(
    "company_os_instance_send",
    "Send a message to a Company OS address as your principal: instance:<agent> (also agent:, run:) delivers into your direct channel with that agent and wakes it; mcp:<principal> delivers to an outside harness; email:<address> goes to a known contact only after a person approves (first call returns approval_required, repeat it after approval) and is queued for the mail worker, never transmitted by Company OS. Requires confirm=true.",
    {
      company_id: companyId,
      to: z.string().trim().min(3).max(400),
      body: z.string().trim().min(1).max(16_384),
      subject: z.string().trim().min(1).max(500).optional(),
      idempotency_key: z.string().trim().min(1).max(300).optional(),
      confirm,
    },
    (input) => tools.company_os_instance_send(input),
  );

  const instanceView = {
    company_id: companyId,
    agent: z.string().trim().min(1).max(200).describe("Agent name or id."),
    limit: z.number().int().min(1).max(200).optional(),
    before: z
      .string()
      .datetime({ offset: true })
      .optional()
      .describe("Page with the previous result's next_before."),
  };

  tool(
    "company_os_instance_events",
    "Read-only. What reached an agent instance, newest first: direct messages from others (ids and channels, never bodies) and the wakes recorded for it.",
    instanceView,
    (input) => tools.company_os_instance_events(input),
  );

  tool(
    "company_os_instance_journal",
    "Read-only. What an agent instance did, newest first: its runs and their execution events, messages it sent, and email it asked to send with each one's status.",
    instanceView,
    (input) => tools.company_os_instance_journal(input),
  );

  assertCompanyOsMcpToolScopeSatisfied(toolScope, registeredTools);
  return { server, client, toolScope, registeredTools, toolDefinitions };
}

export async function startCompanyOsMcpStdio(
  options: CompanyOsMcpServerOptions = {},
): Promise<CompanyOsMcpServer> {
  const runtime = createCompanyOsMcpServer(options);
  const transport = new StdioServerTransport();
  await runtime.server.connect(transport);
  return runtime;
}
