import { readFileSync, statSync } from "node:fs";

import {
  ApprovalRequiredError,
  CompanyOsMcpClient,
  createCompanyOsToolHandlers,
  PlannedMutationError,
  resolveConfig,
  type JsonObject,
  type JsonValue,
} from "./client.js";
import { bootstrapCompanion } from "./bootstrap.js";
import { connectCompanyOsHost } from "./integration.js";
import { connectCompanyOsOmp } from "./omp-integration.js";
import { runTerminalChat } from "./terminal-chat.js";
import { resolveTerminalChatClient, verifyTerminalChatCompany } from "./terminal-chat-client.js";
import { defaultCliAuth, resolveCliClient, type CliAuthService } from "./cli-client.js";
import { runCliDoctor } from "./cli-doctor.js";
import {
  defaultSetupEnvironment,
  detectSetupAgents,
  runInteractiveSetup,
  runSetup,
  selectSetupAgents,
} from "./setup.js";
import type { CompanyOsCliCommand, CompletionResource } from "./cli-command.js";
import { approvalPendingOutcome, classifyError, CliUsageError, exitCodeFor } from "./cli-errors.js";
import {
  cliSchema,
  cliVersion,
  commandForArgv,
  commandMap,
  findCommand,
  helpFor,
  parseCommandLine,
  parseMapFlag,
  rootHelp,
} from "./cli-parse.js";
import {
  collectAllPages,
  extractGlobalOptions,
  renderValue,
  type GlobalOptions,
  type Terminal,
} from "./cli-output.js";
import {
  cachedIdLister,
  candidatesFromPayload,
  completeWords,
  completionScript,
  formatCandidates,
  type Candidate,
} from "./cli-completions.js";
import { buildToday, gatherToday, renderToday } from "./cli-today.js";
import { runAgentSetup, skillMarkdown } from "./cli-agent.js";
import { runLauncher } from "./cli-launcher.js";
import { executeMcpCommand, mcpExitCode, parseMcpArgs, renderMcpResult } from "./mcp-cli.js";
import { executeActionCli } from "./action-cli.js";

export type { CliAuthService } from "./cli-client.js";
export type { CompanyOsCliCommand } from "./cli-command.js";

/**
 * Parse operator CLI argv into one command. The surface is defined once in
 * `cli-spec.ts`; this keeps the historical entry point and hands `help mcp`
 * to the MCP sub-CLI's own help.
 */
export function parseCliArgs(
  argv: string[],
  env: Record<string, string | undefined> = process.env,
): CompanyOsCliCommand {
  const command = parseCommandLine(argv, env);
  if (command.kind === "help" && command.topic?.[0]?.toLowerCase() === "mcp") {
    return { kind: "mcp", command: parseMcpArgs(["help", ...command.topic.slice(1)]) };
  }
  return command;
}

type CompanyOsTools = ReturnType<typeof createCompanyOsToolHandlers>;

const DOCUMENT_PROFILE_SCHEMA = "company_os.document_brand_profile.v1";
const INVOICE_FORMAT_SCHEMA = "company_os.invoice_format.v1";
const MAX_DOCUMENT_PROFILE_FILE_BYTES = 128 * 1024;

function asJsonObject(value: unknown): JsonObject | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonObject)
    : undefined;
}

function isJsonValue(value: unknown): value is JsonValue {
  if (value === null || typeof value === "string" || typeof value === "boolean") return true;
  if (typeof value === "number") return Number.isFinite(value);
  if (Array.isArray(value)) return value.every(isJsonValue);
  if (typeof value === "object") {
    return Object.values(value as Record<string, unknown>).every(isJsonValue);
  }
  return false;
}

function readDocumentProfileFile(filePath: string): JsonValue {
  const resolvedPath = filePath.trim();
  if (!resolvedPath) throw new Error("--file must name a JSON document profile file");
  let size: number;
  let isFile: boolean;
  try {
    const stat = statSync(resolvedPath);
    size = stat.size;
    isFile = stat.isFile();
  } catch (error) {
    throw new Error(
      `cannot read document profile file ${resolvedPath}: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (!isFile) throw new Error(`document profile path is not a regular file: ${resolvedPath}`);
  if (size > MAX_DOCUMENT_PROFILE_FILE_BYTES) {
    throw new Error(
      `document profile file is too large (${size} bytes; maximum is ${MAX_DOCUMENT_PROFILE_FILE_BYTES})`,
    );
  }
  let raw: string;
  try {
    raw = readFileSync(resolvedPath, "utf8");
  } catch (error) {
    throw new Error(
      `cannot read document profile file ${resolvedPath}: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    throw new Error(
      `document profile file is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (!isJsonValue(parsed)) throw new Error("document profile file must contain JSON data");
  return parsed;
}

function embeddedDocumentProfile(value: JsonValue): JsonValue {
  const object = asJsonObject(value);
  const embedded = object?.document_profile;
  return embedded !== undefined ? embedded : value;
}

function requireFullDocumentProfile(value: JsonValue): JsonObject {
  const candidate = embeddedDocumentProfile(value);
  const object = asJsonObject(candidate);
  if (!object) throw new Error("document profile must be a JSON object");
  if (object.schema !== DOCUMENT_PROFILE_SCHEMA) {
    throw new Error(`document profile schema must be ${DOCUMENT_PROFILE_SCHEMA}`);
  }
  if (!asJsonObject(object.brand) || !asJsonObject(object.invoice_format)) {
    throw new Error("document profile must contain object fields brand and invoice_format");
  }
  return object;
}

function invoiceFormatFromFile(value: JsonValue): JsonObject {
  const candidate = embeddedDocumentProfile(value);
  const object = asJsonObject(candidate);
  if (!object) throw new Error("invoice format must be a JSON object");
  if (object.schema === DOCUMENT_PROFILE_SCHEMA) {
    const invoiceFormat = asJsonObject(object.invoice_format);
    if (!invoiceFormat)
      throw new Error("document profile must contain object field invoice_format");
    return invoiceFormat;
  }
  const nested = asJsonObject(object.invoice_format);
  if (nested) return nested;
  if (object.schema === INVOICE_FORMAT_SCHEMA) {
    const { schema: _schema, ...format } = object;
    return format;
  }
  return object;
}

async function documentProfilePayload(
  command: Extract<CompanyOsCliCommand, { kind: "document_profile_set" }>,
  tools: CompanyOsTools,
): Promise<JsonValue> {
  const fileValue = readDocumentProfileFile(command.file);
  const candidate = embeddedDocumentProfile(fileValue);
  const candidateObject = asJsonObject(candidate);
  if (command.section === "profile" || candidateObject?.schema === DOCUMENT_PROFILE_SCHEMA) {
    return requireFullDocumentProfile(candidate);
  }
  const current = await tools.company_os_get_document_profile({ company_id: command.companyId });
  if (!isJsonValue(current))
    throw new Error("Company OS document profile response was not valid JSON");
  const currentProfile = requireFullDocumentProfile(current);
  return {
    ...currentProfile,
    invoice_format: invoiceFormatFromFile(fileValue),
  };
}

export async function executeCli(
  command: CompanyOsCliCommand,
  client?: CompanyOsMcpClient,
  auth?: CliAuthService,
): Promise<unknown> {
  if (command.kind === "help") return helpFor(command.topic);
  if (command.kind === "schema") return cliSchema(command.topic);
  if (command.kind === "completions") return completionScript(command.shell);
  if (command.kind === "agent_skill") return skillMarkdown();
  if (command.kind === "launcher" || command.kind === "action") {
    throw new Error(`${command.kind} commands are run by the CLI entrypoint`);
  }
  if (command.kind === "agent_setup") {
    if (!command.yes && !command.dryRun && !command.status) {
      throw new CliUsageError(
        "agent setup writes your agent's config; pass --yes to apply, or --status / --dry-run to preview",
        "agent setup",
      );
    }
    return runAgentSetup(command, defaultSetupEnvironment(), process.env.HSMII_HOME);
  }
  const authService = auth ?? defaultCliAuth(command.kind === "login" ? command.openBrowser : true);
  if (command.kind === "complete") {
    const lister = cachedIdLister(async (resource) =>
      fetchCompletionIds(resource, client ?? (await resolveCliClient(authService))),
    );
    return formatCandidates(await completeWords(command.words, lister));
  }
  if (command.kind === "mcp") {
    if (command.command.kind === "connect") {
      return executeCli(parseCliArgs(["connect", ...command.command.args]), client, authService);
    }
    return executeMcpCommand(command.command, { auth: authService, client });
  }
  if (command.kind === "login") {
    const input = {
      consoleUrl: command.consoleUrl,
      company: command.company,
      force: command.force,
    };
    return command.device ? authService.loginDevice(input) : authService.login(input);
  }
  if (command.kind === "auth_status") return authService.status();
  if (command.kind === "logout") return authService.logout();
  if (command.kind === "chat")
    throw new Error("Terminal chat must be started by the Company OS CLI host");
  if (command.kind === "company_use") return authService.login({ company: command.company });
  if (command.kind === "connect_omp")
    return connectCompanyOsOmp({ auth: authService, agentDir: command.agentDir });
  if (command.kind === "setup") {
    if (!command.yes && !command.dryRun) {
      throw new CliUsageError(
        "setup writes your agents' MCP configs; run it in a terminal to review first, or pass --yes (or --dry-run)",
        "setup",
      );
    }
    const env = defaultSetupEnvironment();
    return runSetup({
      agents: selectSetupAgents(command.agents, await detectSetupAgents(env)),
      apiBase: command.apiBase,
      authHome: command.authHome ?? process.env.HSMII_HOME,
      dryRun: command.dryRun,
      env,
    });
  }
  if (command.kind === "connect") {
    if (command.start) {
      await bootstrapCompanion({
        installDir: command.installDir,
        installer: command.installer,
        openBrowser: command.openBrowser,
        apiBase: command.apiBase,
      });
    }
    return connectCompanyOsHost({
      host: command.host,
      projectDir: command.projectDir,
      apiBase: command.apiBase,
      authHome: command.installDir ?? process.env.HSMII_HOME ?? process.env.COMPANY_OS_INSTALL_DIR,
    });
  }
  const resolvedClient = client ?? (await resolveCliClient(authService));
  const tools = createCompanyOsToolHandlers(resolvedClient) as CompanyOsTools;
  if (
    command.kind === "document_profile_set" &&
    resolvedClient.approvalMode === "strict" &&
    command.confirm !== true &&
    !command.dryRun
  ) {
    throw new ApprovalRequiredError("updating the governed company document profile");
  }
  if (
    command.kind === "api" &&
    command.method !== "GET" &&
    resolvedClient.approvalMode === "strict" &&
    !command.confirm &&
    !command.dryRun
  ) {
    throw new ApprovalRequiredError(`${command.method} ${command.path}`);
  }
  if (command.kind === "today") {
    const report = buildToday(
      await gatherToday(tools, command.companyId, command.limit ?? 5),
      Math.floor(Date.now() / 1000),
      command.companyId ?? resolvedClient.defaultCompanyId,
      command.limit,
    );
    return report;
  }
  if ("dryRun" in command && command.dryRun) {
    // planMutations turns every non-GET into PlannedMutationError inside the
    // client, so the real handler path runs (including authoritative
    // pre-reads) while the mutation itself is captured instead of sent.
    resolvedClient.planMutations = true;
    try {
      return await dispatchCommand({ ...command, confirm: true }, tools, resolvedClient);
    } catch (error) {
      if (error instanceof PlannedMutationError) {
        return { dry_run: true, planned_request: error.plan };
      }
      throw error;
    } finally {
      resolvedClient.planMutations = false;
    }
  }
  return dispatchCommand(command, tools, resolvedClient);
}

const MAX_API_INPUT_BYTES = 1024 * 1024;

function readApiInput(source: string): unknown {
  let raw: string;
  try {
    if (source === "-") {
      raw = readFileSync(0, "utf8");
    } else {
      const stat = statSync(source);
      if (!stat.isFile()) throw new Error("not a regular file");
      if (stat.size > MAX_API_INPUT_BYTES)
        throw new Error(`larger than ${MAX_API_INPUT_BYTES} bytes`);
      raw = readFileSync(source, "utf8");
    }
  } catch (error) {
    throw new CliUsageError(
      `cannot read --input ${source}: ${error instanceof Error ? error.message : String(error)}`,
      "api",
    );
  }
  if (Buffer.byteLength(raw) > MAX_API_INPUT_BYTES)
    throw new CliUsageError(`--input is larger than ${MAX_API_INPUT_BYTES} bytes`, "api");
  try {
    return JSON.parse(raw);
  } catch (error) {
    throw new CliUsageError(
      `--input is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
      "api",
    );
  }
}

/** The JSON body for `company-os api`: --input, with --field values merged over it. */
function apiBody(command: Extract<CompanyOsCliCommand, { kind: "api" }>): unknown {
  const base = command.input !== undefined ? readApiInput(command.input) : undefined;
  if (Object.keys(command.fields).length === 0) return base;
  if (base !== undefined && (base === null || typeof base !== "object" || Array.isArray(base))) {
    throw new CliUsageError("--field needs --input to be a JSON object", "api");
  }
  return { ...(base as Record<string, unknown> | undefined), ...command.fields };
}

/** One bounded list read per resource, reduced to id + label for completion. */
async function fetchCompletionIds(
  resource: CompletionResource,
  client: CompanyOsMcpClient,
): Promise<Candidate[]> {
  const tools = createCompanyOsToolHandlers(client) as CompanyOsTools;
  switch (resource) {
    case "company":
      return candidatesFromPayload(await tools.company_os_list_companies());
    case "task":
      return candidatesFromPayload(await tools.company_os_list_tasks({ limit: 50 }));
    case "run":
      return candidatesFromPayload(await tools.company_os_list_agent_runs({ limit: 50 }));
    case "approval":
      return candidatesFromPayload(
        await tools.company_os_list_approvals({ status: "pending", limit: 50 }),
      );
    case "receipt":
      return candidatesFromPayload(await tools.company_os_list_receipts({}));
  }
}

async function dispatchCommand(
  command: CompanyOsCliCommand,
  tools: CompanyOsTools,
  client: CompanyOsMcpClient,
): Promise<unknown> {
  switch (command.kind) {
    case "api":
      return client.request(command.method, command.path, {
        query: command.query,
        body: apiBody(command),
        ...(command.idempotencyKey
          ? { headers: { "Idempotency-Key": command.idempotencyKey } }
          : {}),
      });
    case "company_list":
      return tools.company_os_list_companies();
    case "document_profile_show":
      return tools.company_os_get_document_profile({ company_id: command.companyId });
    case "document_profile_set":
      return tools.company_os_set_document_profile({
        company_id: command.companyId,
        document_profile: await documentProfilePayload(command, tools),
        confirm: command.confirm,
      });
    case "vocabulary":
      return tools.company_os_operator_vocabulary();
    case "utilities":
      return tools.company_os_operator_utilities();
    case "utility":
      return tools.company_os_operator_utility({
        company_id: command.companyId,
        utility: command.utility,
        run_id: command.runId,
        limit: command.limit,
      });
    case "memory_search":
      return tools.company_os_search_memory({
        company_id: command.companyId,
        q: command.query,
        scope: command.scope,
        latest_only: command.latestOnly ? true : undefined,
        artifact_type: command.artifactType,
      });
    case "task_list":
      return tools.company_os_list_tasks({
        company_id: command.companyId,
        state: command.state,
        agent: command.agent,
        limit: command.limit,
        offset: command.offset,
      });
    case "task_show":
      return tools.company_os_get_task({
        company_id: command.companyId,
        task_id: command.taskId,
      });
    case "task_assign":
      return tools.company_os_assign_task({
        company_id: command.companyId,
        task_id: command.taskId,
        agent: command.agent,
        confirm: command.confirm,
      });
    case "task_create":
      return tools.company_os_create_task({
        company_id: command.companyId,
        title: command.title,
        specification: command.specification,
        owner_persona: command.ownerPersona,
        priority: command.priority,
        idempotency_key: command.idempotencyKey,
        confirm: command.confirm,
      });
    case "task_events":
      return tools.company_os_list_task_events({
        company_id: command.companyId,
        task_id: command.taskId,
        after_seq: command.afterSeq,
        limit: command.limit,
      });
    case "task_run":
      return tools.company_os_execute_task({
        company_id: command.companyId,
        task_id: command.taskId,
        prompt: command.prompt,
        skill_slug: command.skillSlug,
        risk_level: command.riskLevel,
        backend: command.backend,
        worker_lane: command.workerLane,
        resume_if_stale: command.resumeIfStale,
        idempotency_key: command.idempotencyKey,
        confirm: command.confirm,
      });
    case "task_cancel":
      return tools.company_os_set_task_state({
        company_id: command.companyId,
        task_id: command.taskId,
        state: "cancelled",
        reason: command.reason,
        confirm: command.confirm,
      });
    case "run_events":
      return tools.company_os_list_run_events({
        company_id: command.companyId,
        run_id: command.runId,
        after_seq: command.afterSeq,
        through_seq: command.throughSeq,
        limit: command.limit,
      });
    case "run_pause":
      return tools.company_os_pause_run({
        company_id: command.companyId,
        run_id: command.runId,
        reason: command.reason,
        deadline_ms: command.holdMs !== undefined ? Date.now() + command.holdMs : undefined,
        idempotency_key: command.idempotencyKey,
        confirm: command.confirm,
      });
    case "run_resume":
      return tools.company_os_resume_run({
        company_id: command.companyId,
        run_id: command.runId,
        reason: command.reason,
        idempotency_key: command.idempotencyKey,
        confirm: command.confirm,
      });
    case "approval_list":
      return tools.company_os_list_approvals({
        company_id: command.companyId,
        status: command.status,
        limit: command.limit,
        offset: command.offset,
      });
    case "approval_show":
      return tools.company_os_show_approval({
        company_id: command.companyId,
        approval_id: command.approvalId,
      });
    case "approval_decide":
      return tools.company_os_decide_approval({
        company_id: command.companyId,
        approval_id: command.approvalId,
        decision: command.decision,
        reason: command.reason,
        confirm: command.confirm,
      });
    case "receipt_list":
      return tools.company_os_list_receipts({
        company_id: command.companyId,
        limit: command.limit,
      });
    case "receipt_show":
      return tools.company_os_show_receipt({
        company_id: command.companyId,
        receipt_id: command.receiptId,
      });
    case "receipt_verify":
      return tools.company_os_verify_receipt({
        company_id: command.companyId,
        receipt_id: command.receiptId,
      });
    case "verify_task":
      return tools.company_os_verify_task({
        company_id: command.companyId,
        task_id: command.taskId,
      });
    case "verify_run":
      return tools.company_os_verify_run({
        company_id: command.companyId,
        run_id: command.runId,
      });
    case "ps":
      return tools.company_os_list_agent_runs({
        company_id: command.companyId,
        task_id: command.taskId,
        status: command.status,
        limit: command.limit,
        offset: command.offset,
      });
    case "run_story":
      return tools.company_os_run_story({ company_id: command.companyId, run_id: command.runId });
    case "timeline":
      return tools.company_os_workflow_frame_timeline({
        company_id: command.companyId,
        run_id: command.runId,
      });
    case "diff":
      return tools.company_os_workflow_frame_diff({
        company_id: command.companyId,
        run_id: command.runId,
        from_frame_id: command.fromFrameId,
        to_frame_id: command.toFrameId,
      });
    case "preview":
      return tools.company_os_workflow_frame_operation_preview({
        company_id: command.companyId,
        run_id: command.runId,
        frame_id: command.frameId,
        operation: command.operation,
      });
    case "frame_operation":
      return command.operation === "rewind"
        ? tools.company_os_rewind({
            company_id: command.companyId,
            run_id: command.runId,
            frame_id: command.frameId,
          })
        : tools.company_os_replay({
            company_id: command.companyId,
            run_id: command.runId,
            frame_id: command.frameId,
          });
    case "steer":
      return tools.company_os_steer({
        company_id: command.companyId,
        run_id: command.runId,
        text: command.text,
        confirm: command.confirm,
      });
    case "prepare_fork":
      return tools.company_os_prepare_successor_fork({
        company_id: command.companyId,
        run_id: command.runId,
        frame_id: command.frameId,
        source_checkpoint_id: command.sourceCheckpointId,
        branches: command.branches,
        confirm: command.confirm,
      });
    case "select_winner":
      return tools.company_os_select_run_fork_winner({
        company_id: command.companyId,
        fork_id: command.forkId,
        winner_branch_id: command.winnerBranchId,
        rationale: command.rationale,
        confirm: command.confirm,
      });
  }
}

type RunEventsCommand = Extract<CompanyOsCliCommand, { kind: "run_events" }>;
type TaskRunCommand = Extract<CompanyOsCliCommand, { kind: "task_run" }>;

type FollowRunEventsOptions = {
  stdout?: (text: string) => void;
  sleep?: (milliseconds: number) => Promise<void>;
  maxPolls?: number;
};

function objectValue(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function emitRunEventPage(
  value: unknown,
  stdout: (text: string) => void,
  previousSeq: number,
): number {
  const page = objectValue(value);
  const events = Array.isArray(page?.events) ? page.events : [];
  for (const event of events) stdout(`${JSON.stringify(event)}\n`);
  const lastSeq = page?.last_seq;
  return typeof lastSeq === "number" && Number.isSafeInteger(lastSeq) && lastSeq >= previousSeq
    ? lastSeq
    : previousSeq;
}

function canonicalRunState(value: unknown): { status: string; terminal: boolean } {
  const run = objectValue(objectValue(value)?.run);
  const status = run?.status;
  const terminal = run?.terminal;
  if (typeof status !== "string" || typeof terminal !== "boolean") {
    throw new Error("Company OS run story did not contain canonical run.status and run.terminal");
  }
  return { status: status.trim().toLowerCase(), terminal };
}

export async function followRunEvents(
  command: RunEventsCommand,
  client?: CompanyOsMcpClient,
  options: FollowRunEventsOptions = {},
  auth?: CliAuthService,
): Promise<{ run_id: string; status: string; last_seq: number }> {
  const stdout = options.stdout ?? ((text: string) => process.stdout.write(text));
  const sleep =
    options.sleep ??
    ((milliseconds: number) => new Promise((resolve) => setTimeout(resolve, milliseconds)));
  const maxPolls = options.maxPolls ?? Number.POSITIVE_INFINITY;
  if (!(maxPolls > 0)) throw new Error("follow maxPolls must be positive");
  let afterSeq = command.afterSeq ?? 0;
  const limit = command.limit ?? 200;

  for (let poll = 0; poll < maxPolls; poll += 1) {
    const page = await executeCli({ ...command, afterSeq, limit, follow: false }, client, auth);
    afterSeq = emitRunEventPage(page, stdout, afterSeq);
    const story = await executeCli(
      { kind: "run_story", view: "inspect", companyId: command.companyId, runId: command.runId },
      client,
      auth,
    );
    const state = canonicalRunState(story);
    if (state.terminal) {
      const trailing = await executeCli(
        { ...command, afterSeq, limit, follow: false },
        client,
        auth,
      );
      afterSeq = emitRunEventPage(trailing, stdout, afterSeq);
      return { run_id: command.runId, status: state.status, last_seq: afterSeq };
    }
    await sleep(command.pollMs ?? 1_000);
  }
  throw new Error(
    `run ${command.runId} did not reach a terminal status within the configured poll bound`,
  );
}

function runIdFromTaskExecution(value: unknown): string {
  const response = objectValue(value);
  const direct = response?.run_id;
  if (typeof direct === "string" && direct.trim()) return direct;
  const nested = objectValue(response?.run)?.id;
  if (typeof nested === "string" && nested.trim()) return nested;
  throw new Error("Company OS task execution did not return a canonical run_id");
}

export async function runTaskAndWatch(
  command: TaskRunCommand,
  client?: CompanyOsMcpClient,
  options: FollowRunEventsOptions = {},
  auth?: CliAuthService,
): Promise<{ run_id: string; status: string; last_seq: number }> {
  const stdout = options.stdout ?? ((text: string) => process.stdout.write(text));
  const started = await executeCli({ ...command, watch: false }, client, auth);
  stdout(`${JSON.stringify(started)}\n`);
  const runId = runIdFromTaskExecution(started);
  return followRunEvents(
    {
      kind: "run_events",
      companyId: command.companyId,
      runId,
      follow: true,
    },
    client,
    options,
    auth,
  );
}

/** The root help. Per-command help comes from `helpFor(["task", "run"])`. */
export function helpText(): string {
  return rootHelp();
}

/** The stderr payload for any thrown value; kept for callers that format errors themselves. */
export function errorPayload(error: unknown): Record<string, unknown> {
  return classifyError(error).payload;
}

async function runSetupInTerminal(
  command: Extract<CompanyOsCliCommand, { kind: "setup" }>,
): Promise<{ ok: boolean }> {
  const { createInterface } = await import("node:readline/promises");
  // Prompts go to stderr so stdout carries only the JSON report.
  const terminal = createInterface({ input: process.stdin, output: process.stderr });
  try {
    return await runInteractiveSetup(
      {
        ask: (question) => terminal.question(question),
        write: (text) => process.stderr.write(text),
      },
      { apiBase: command.apiBase, authHome: command.authHome ?? process.env.HSMII_HOME },
    );
  } finally {
    terminal.close();
  }
}

async function askOnTerminal(question: string): Promise<boolean> {
  const { createInterface } = await import("node:readline/promises");
  const terminal = createInterface({ input: process.stdin, output: process.stderr });
  try {
    return /^y(?:es)?$/i.test((await terminal.question(question)).trim());
  } finally {
    terminal.close();
  }
}

export type CliIo = {
  stdout?: (text: string) => void;
  stderr?: (text: string) => void;
  env?: Record<string, string | undefined>;
  terminal?: Terminal;
  /** Ask a yes/no question on the terminal. Only called when prompting is allowed. */
  ask?: (question: string) => Promise<boolean>;
  client?: CompanyOsMcpClient;
  auth?: CliAuthService;
  /** Run a launcher verb; defaults to spawning the stack launcher. */
  launcher?: (args: readonly string[]) => Promise<number>;
};

function processTerminal(): Terminal {
  return {
    stdoutIsTTY: process.stdout.isTTY === true,
    stdinIsTTY: process.stdin.isTTY === true,
    stderrIsTTY: process.stderr.isTTY === true,
  };
}

const PAGED_KINDS = new Set<CompanyOsCliCommand["kind"]>(["task_list", "approval_list", "ps"]);

/** A governed mutation the caller has not confirmed and is not previewing. */
function awaitsConfirmation(command: CompanyOsCliCommand): boolean {
  if (!("confirm" in command) || command.confirm !== false) return false;
  if ("dryRun" in command && command.dryRun) return false;
  return !(command.kind === "api" && command.method === "GET");
}

/** verify/receipt verify: drift, or a supported verification that did not verify. */
function checkFailed(command: CompanyOsCliCommand, value: unknown): boolean {
  if (
    command.kind !== "verify_task" &&
    command.kind !== "verify_run" &&
    command.kind !== "receipt_verify"
  )
    return false;
  const record = objectValue(value);
  if (!record) return false;
  if (record.has_drift === true) return true;
  if (record.verification_supported === false) return false;
  return record.verified === false;
}

function writeError(
  classified: ReturnType<typeof classifyError>,
  stderr: (text: string) => void,
  humanReadable: boolean,
): void {
  if (humanReadable) {
    const message =
      typeof classified.payload.message === "string" ? classified.payload.message : classified.kind;
    stderr(
      `Error (${classified.kind}): ${message}\n${classified.hint ? `Hint: ${classified.hint}\n` : ""}`,
    );
    return;
  }
  // One line, so a caller can read the last stderr line as the error.
  stderr(`${JSON.stringify(classified.payload)}\n`);
}

export async function main(argv = process.argv.slice(2), io: CliIo = {}): Promise<number> {
  const stdout = io.stdout ?? ((text: string) => process.stdout.write(text));
  const stderr = io.stderr ?? ((text: string) => process.stderr.write(text));
  const env = io.env ?? process.env;
  const terminal = io.terminal ?? processTerminal();
  const ask = io.ask ?? askOnTerminal;
  const first = argv[0]?.replaceAll("_", "-").toLowerCase();
  try {
    if (first === "--version" || argv[0] === "-V" || first === "version") {
      stdout(`${cliVersion()}\n`);
      return 0;
    }
    const mapFormat = parseMapFlag(argv[0]);
    if (mapFormat) {
      stdout(`${commandMap(mapFormat)}\n`);
      return 0;
    }
    if (argv[0] === "__complete") {
      // Completion is best effort: never an error, never a prompt.
      try {
        const command = parseCliArgs(argv, env);
        const value = await executeCli(command, io.client, io.auth);
        if (typeof value === "string" && value) stdout(`${value}\n`);
      } catch {
        // Nothing to offer.
      }
      return 0;
    }
    // mcp and action keep their own flags; global flags would change their meaning.
    const own = first === "mcp" || first === "action";
    const extracted = extractGlobalOptions(own ? [] : argv, env, terminal);
    const options = extracted.options;
    const command = parseCliArgs(own ? argv : extracted.argv, env);

    switch (command.kind) {
      case "help":
        if (options.explicitFormat && options.format === "json") {
          stdout(`${JSON.stringify(cliSchema(command.topic), null, 2)}\n`);
        } else {
          stdout(`${command.topic?.length ? helpFor(command.topic) : rootHelp(env)}\n`);
        }
        return 0;
      case "schema":
        stdout(`${JSON.stringify(cliSchema(command.topic), null, 2)}\n`);
        return 0;
      case "launcher":
        return await (io.launcher ?? ((args) => runLauncher(args, env)))(command.args);
      case "action": {
        const value = await executeActionCli(command.args);
        stdout(`${JSON.stringify(value, null, 2)}\n`);
        return (value as { status?: string }).status === "failed" ? 1 : 0;
      }
      case "chat": {
        const { client: chatClient, companyId } = await resolveTerminalChatClient(defaultCliAuth());
        const companyName = await verifyTerminalChatCompany(chatClient, companyId);
        return await runTerminalChat(chatClient, companyId, {
          companyName,
          threadId: command.threadId,
        });
      }
      case "mcp": {
        if (command.command.kind === "serve") {
          // The CLI-bound entrypoint owns the stdio transport. Never print a CLI
          // result to stdout after it attaches: stdout is MCP JSON-RPC only.
          await import("./omp-mcp.js");
          return typeof process.exitCode === "number" ? process.exitCode : 0;
        }
        const value = await executeCli(command, io.client, io.auth);
        stdout(`${renderMcpResult(command.command, value)}\n`);
        return mcpExitCode(command.command, value);
      }
      case "setup": {
        const interactive = !command.yes && !command.dryRun && !command.agents && !options.noInput;
        const report = interactive
          ? await runSetupInTerminal(command)
          : ((await executeCli(command)) as { ok: boolean });
        stdout(`${JSON.stringify(report, null, 2)}\n`);
        return report.ok ? 0 : 1;
      }
      case "agent_setup": {
        let current = command;
        if (!command.yes && !command.dryRun && !command.status) {
          if (options.noInput) {
            throw new CliUsageError(
              "agent setup writes your agent's config; pass --yes to apply, or --status / --dry-run to preview",
              "agent setup",
            );
          }
          const preview = await executeCli({ ...command, dryRun: true }, io.client, io.auth);
          stderr(`${JSON.stringify(preview, null, 2)}\n`);
          if (!(await ask(`Apply this setup for ${command.client}? [y/N] `))) {
            stderr("Cancelled; nothing was written.\n");
            return exitCodeFor("confirmation_required");
          }
          current = { ...command, yes: true };
        }
        const report = (await executeCli(current, io.client, io.auth)) as { ok: boolean };
        stdout(
          `${renderValue(report, { ...options, format: options.explicitFormat ? options.format : "json" })}\n`,
        );
        return report.ok ? 0 : 1;
      }
      default:
        break;
    }

    if (command.kind === "utility" && command.utility === "doctor") {
      const report = await runCliDoctor(command);
      stdout(
        `${renderValue(report, { ...options, format: options.explicitFormat ? options.format : "json" })}\n`,
      );
      return report.ok ? 0 : exitCodeFor("check_failed");
    }
    const streaming =
      (command.kind === "task_run" && command.watch && !command.dryRun) ||
      (command.kind === "run_events" && command.follow);
    if (streaming && (options.fields || options.all)) {
      throw new CliUsageError(
        "--fields and --all do not apply to streams",
        command.kind === "task_run" ? "task run" : "run events",
      );
    }
    if (options.all && !PAGED_KINDS.has(command.kind)) {
      throw new CliUsageError("--all applies to task list, run list, and approval list");
    }

    let runnable: CompanyOsCliCommand = command;
    if (
      awaitsConfirmation(command) &&
      !options.noInput &&
      resolveConfig(env).approvalMode === "strict"
    ) {
      const preview = await executeCli(
        { ...command, dryRun: true } as CompanyOsCliCommand,
        io.client,
        io.auth,
      );
      stderr(`${JSON.stringify(preview, null, 2)}\n`);
      if (!(await ask("Send this request to Company OS? [y/N] "))) {
        stderr("Cancelled; nothing was sent.\n");
        return exitCodeFor("confirmation_required");
      }
      runnable = { ...command, confirm: true } as CompanyOsCliCommand;
    }

    if (runnable.kind === "task_run" && runnable.watch && !runnable.dryRun) {
      const value = await runTaskAndWatch(runnable, io.client, { stdout }, io.auth);
      stdout(`${JSON.stringify(value)}\n`);
      return 0;
    }
    if (runnable.kind === "run_events" && runnable.follow) {
      const value = await followRunEvents(runnable, io.client, { stdout }, io.auth);
      stdout(`${JSON.stringify(value)}\n`);
      return 0;
    }

    const paged = runnable;
    const value =
      options.all &&
      (paged.kind === "task_list" || paged.kind === "approval_list" || paged.kind === "ps")
        ? await collectAllPages((offset) =>
            executeCli(
              { ...paged, offset: offset ?? paged.offset, limit: paged.limit ?? 200 },
              io.client,
              io.auth,
            ),
          )
        : await executeCli(runnable, io.client, io.auth);

    if (runnable.kind === "today" && options.format === "table" && !options.fields) {
      stdout(
        `${renderToday(value as ReturnType<typeof buildToday>, process.stdout.columns || 120)}\n`,
      );
      return 0;
    }
    stdout(`${renderValue(value, options)}\n`);
    if ("confirm" in runnable && approvalPendingOutcome(value)) {
      stderr(
        `${JSON.stringify({
          outcome: "approval_pending",
          kind: "approval_pending",
          exit_code: exitCodeFor("approval_pending"),
          hint: "company-os approval list --status pending",
        })}\n`,
      );
      return exitCodeFor("approval_pending");
    }
    if (checkFailed(runnable, value)) return exitCodeFor("check_failed");
    return 0;
  } catch (error) {
    const spec = commandForArgv(argv);
    const list = spec ? findCommand([spec.path[0], "list"]) : undefined;
    const classified = classifyError(error, argv, {
      command: spec?.path.join(" "),
      listCommand: list?.path.join(" "),
    });
    writeError(classified, stderr, terminal.stderrIsTTY);
    return classified.exitCode;
  }
}
