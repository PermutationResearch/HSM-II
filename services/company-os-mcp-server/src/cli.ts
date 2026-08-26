import {
  ApprovalRequiredError,
  CompanyOsMcpApiError,
  CompanyOsMcpClient,
  createCompanyOsToolHandlers,
  resolveConfig,
} from "./client.js";
import { bootstrapCompanion } from "./bootstrap.js";
import { connectCompanyOsHost, type CompanyOsHost } from "./integration.js";
import {
  CompanyOsCliAuth,
  LoopbackBrowserAuthorization,
  SystemKeychainCredentialStore,
  type CliLoginInput,
} from "./cli-auth.js";

type StringFlags = Record<string, string | undefined>;
type OperatorUtility = "doctor" | "status" | "usage" | "cost" | "mcp" | "context" | "stats";

export type CompanyOsCliCommand =
  | { kind: "help" }
  | {
      kind: "login";
      consoleUrl?: string;
      company?: string;
      scopes?: string[];
      device: boolean;
      openBrowser: boolean;
    }
  | { kind: "auth_status" }
  | { kind: "logout" }
  | { kind: "company_list" }
  | { kind: "company_use"; company: string }
  | {
      kind: "connect";
      host: CompanyOsHost;
      projectDir?: string;
      apiBase?: string;
      installDir?: string;
      installer?: string;
      start: boolean;
      openBrowser: boolean;
    }
  | { kind: "vocabulary" }
  | { kind: "utilities" }
  | {
      kind: "utility";
      utility: OperatorUtility;
      companyId?: string;
      runId?: string;
      limit?: number;
    }
  | {
      kind: "ps";
      companyId?: string;
      taskId?: string;
      status?: string;
      limit?: number;
      offset?: number;
    }
  | { kind: "run_story"; view: "inspect" | "what" | "why"; companyId?: string; runId: string }
  | { kind: "timeline"; companyId?: string; runId: string }
  | {
      kind: "diff";
      companyId?: string;
      runId: string;
      fromFrameId: string;
      toFrameId: string;
    }
  | {
      kind: "preview";
      companyId?: string;
      runId: string;
      frameId: string;
      operation: "rewind" | "fork" | "replay";
    }
  | {
      kind: "frame_operation";
      companyId?: string;
      runId: string;
      frameId: string;
      operation: "rewind" | "replay";
    }
  | {
      kind: "steer";
      companyId?: string;
      runId: string;
      text: string;
      confirm: boolean;
    }
  | {
      kind: "prepare_fork";
      companyId?: string;
      runId: string;
      frameId: string;
      sourceCheckpointId: string;
      branches: Array<{ label: string; workspace_slug: string; budget_scope: string }>;
      confirm: boolean;
    }
  | {
      kind: "select_winner";
      companyId?: string;
      forkId: string;
      winnerBranchId: string;
      rationale: string;
      confirm: boolean;
    };

const BOOLEAN_OPTIONS = new Set(["confirm", "device", "help", "no-start", "no-open", "open"]);

function usageError(message: string): Error {
  return new Error(`${message}\n\n${helpText()}`);
}

function parseFlags(tokens: string[], allowed: Set<string>): { positionals: string[]; values: StringFlags; booleans: Set<string> } {
  const positionals: string[] = [];
  const values: StringFlags = {};
  const booleans = new Set<string>();
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (!token.startsWith("--")) {
      positionals.push(token);
      continue;
    }
    const raw = token.slice(2);
    const equals = raw.indexOf("=");
    const name = equals === -1 ? raw : raw.slice(0, equals);
    if (!name || (!allowed.has(name) && !BOOLEAN_OPTIONS.has(name))) {
      throw usageError(`unknown option --${name || ""}`);
    }
    if (BOOLEAN_OPTIONS.has(name)) {
      const inline = equals === -1 ? undefined : raw.slice(equals + 1);
      if (inline === undefined) {
        booleans.add(name);
      } else if (inline === "true") {
        booleans.add(name);
      } else if (inline !== "false") {
        throw usageError(`boolean option --${name} must be true or false`);
      }
      continue;
    }
    const inline = equals === -1 ? undefined : raw.slice(equals + 1);
    const value = inline ?? tokens[++index];
    if (value === undefined || value.startsWith("--")) {
      throw usageError(`option --${name} requires a value`);
    }
    values[name] = value;
  }
  return { positionals, values, booleans };
}

function required(values: StringFlags, name: string): string {
  const value = values[name]?.trim();
  if (!value) throw usageError(`option --${name} is required`);
  return value;
}

function optional(values: StringFlags, name: string): string | undefined {
  const value = values[name]?.trim();
  return value || undefined;
}

function integer(values: StringFlags, name: string, minimum: number, maximum: number): number | undefined {
  const value = optional(values, name);
  if (value === undefined) return undefined;
  if (!/^\d+$/.test(value)) throw usageError(`option --${name} must be an integer`);
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed < minimum || parsed > maximum) {
    throw usageError(`option --${name} must be between ${minimum} and ${maximum}`);
  }
  return parsed;
}

function positionalCount(positionals: string[], count: number, command: string): void {
  if (positionals.length !== count) {
    throw usageError(`${command} expects ${count} positional argument${count === 1 ? "" : "s"}`);
  }
}

function scopes(values: StringFlags): string[] | undefined {
  const raw = optional(values, "scopes");
  if (!raw) return undefined;
  const parsed = raw.split(",").map((scope) => scope.trim()).filter(Boolean);
  if (parsed.length === 0 || parsed.length > 18 || parsed.some((scope) => !/^[a-z][a-z0-9_]*:[a-z][a-z0-9_]*$/.test(scope))) {
    throw usageError("--scopes must be a comma-separated list of bounded Company OS scopes");
  }
  return [...new Set(parsed)];
}

function parseBranches(raw: string): Array<{ label: string; workspace_slug: string; budget_scope: string }> {
  if (raw.length > 16_000) throw usageError("--branches JSON is too large");
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    throw usageError(`--branches must be valid JSON: ${error instanceof Error ? error.message : String(error)}`);
  }
  if (!Array.isArray(parsed) || parsed.length < 2 || parsed.length > 16) {
    throw usageError("--branches must contain between 2 and 16 branch objects");
  }
  return parsed.map((branch, index) => {
    if (!branch || typeof branch !== "object" || Array.isArray(branch)) {
      throw usageError(`branch ${index + 1} must be an object`);
    }
    const candidate = branch as Record<string, unknown>;
    const label = typeof candidate.label === "string" ? candidate.label.trim() : "";
    const workspaceSlug =
      typeof candidate.workspace_slug === "string" ? candidate.workspace_slug.trim() : "";
    const budgetScope = typeof candidate.budget_scope === "string" ? candidate.budget_scope.trim() : "";
    if (!label || label.length > 128 || !workspaceSlug || workspaceSlug.length > 256 || !budgetScope || budgetScope.length > 256) {
      throw usageError(`branch ${index + 1} requires bounded label, workspace_slug, and budget_scope strings`);
    }
    return { label, workspace_slug: workspaceSlug, budget_scope: budgetScope };
  });
}

export function parseCliArgs(argv: string[]): CompanyOsCliCommand {
  if (argv.length === 0 || argv[0] === "help" || argv[0] === "--help") return { kind: "help" };
  const [rawCommand, ...rest] = argv;
  const command = rawCommand.replaceAll("_", "-").toLowerCase();
  if (command === "login") {
    const parsed = parseFlags(rest, new Set(["console-url", "company", "scopes"]));
    positionalCount(parsed.positionals, 0, command);
    return {
      kind: "login",
      consoleUrl: optional(parsed.values, "console-url"),
      company: optional(parsed.values, "company"),
      scopes: scopes(parsed.values),
      device: parsed.booleans.has("device"),
      openBrowser: !parsed.booleans.has("no-open"),
    };
  }
  if (command === "status") {
    const parsed = parseFlags(rest, new Set());
    positionalCount(parsed.positionals, 0, command);
    return { kind: "auth_status" };
  }
  if (command === "logout") {
    const parsed = parseFlags(rest, new Set());
    positionalCount(parsed.positionals, 0, command);
    return { kind: "logout" };
  }
  if (command === "company") {
    const [rawSubcommand, ...tokens] = rest;
    const subcommand = rawSubcommand?.replaceAll("_", "-").toLowerCase();
    if (subcommand === "list") {
      const parsed = parseFlags(tokens, new Set());
      positionalCount(parsed.positionals, 0, "company list");
      return { kind: "company_list" };
    }
    if (subcommand === "use") {
      const parsed = parseFlags(tokens, new Set());
      positionalCount(parsed.positionals, 1, "company use");
      return { kind: "company_use", company: parsed.positionals[0] };
    }
    throw usageError("company expects list or use");
  }
  if (command === "connect") {
    const parsed = parseFlags(rest, new Set(["project-dir", "api-base", "install-dir", "installer"]));
    positionalCount(parsed.positionals, 1, command);
    const host = parsed.positionals[0].toLowerCase();
    if (host !== "claude" && host !== "codex") {
      throw usageError("connect host must be claude or codex");
    }
    return {
      kind: "connect",
      host,
      projectDir: optional(parsed.values, "project-dir"),
      apiBase: optional(parsed.values, "api-base"),
      installDir: optional(parsed.values, "install-dir"),
      installer: optional(parsed.values, "installer"),
      start: !parsed.booleans.has("no-start"),
      // `connect` is a harness-first command. Keep the optional Console
      // available, but never surprise the operator by leaving their terminal
      // for a browser unless they explicitly request it.
      openBrowser: parsed.booleans.has("open") && !parsed.booleans.has("no-open"),
    };
  }
  if (command === "vocabulary" || command === "operator-vocabulary") {
    const parsed = parseFlags(rest, new Set());
    positionalCount(parsed.positionals, 0, command);
    return { kind: "vocabulary" };
  }
  if (command === "utilities" || command === "operator-utilities") {
    const parsed = parseFlags(rest, new Set());
    positionalCount(parsed.positionals, 0, command);
    return { kind: "utilities" };
  }
  if (["doctor", "operator-status", "usage", "cost", "mcp", "context", "stats"].includes(command)) {
    const parsed = parseFlags(rest, new Set(["company-id", "run-id", "limit"]));
    positionalCount(parsed.positionals, 0, command);
    const utility = (command === "operator-status" ? "status" : command) as OperatorUtility;
    const runId = optional(parsed.values, "run-id");
    if (utility === "context" && !runId) {
      throw usageError("context requires --run-id");
    }
    return {
      kind: "utility",
      utility,
      companyId: optional(parsed.values, "company-id"),
      runId,
      limit: integer(parsed.values, "limit", 1, 200),
    };
  }
  if (command === "ps") {
    const parsed = parseFlags(rest, new Set(["company-id", "task-id", "status", "limit", "offset"]));
    positionalCount(parsed.positionals, 0, command);
    return {
      kind: "ps",
      companyId: optional(parsed.values, "company-id"),
      taskId: optional(parsed.values, "task-id"),
      status: optional(parsed.values, "status"),
      limit: integer(parsed.values, "limit", 1, 200),
      offset: integer(parsed.values, "offset", 0, 100_000),
    };
  }
  if (["inspect", "what", "why"].includes(command)) {
    const parsed = parseFlags(rest, new Set(["company-id"]));
    positionalCount(parsed.positionals, 1, command);
    return {
      kind: "run_story",
      view: command as "inspect" | "what" | "why",
      companyId: optional(parsed.values, "company-id"),
      runId: parsed.positionals[0],
    };
  }
  if (command === "timeline") {
    const parsed = parseFlags(rest, new Set(["company-id"]));
    positionalCount(parsed.positionals, 1, command);
    return { kind: "timeline", companyId: optional(parsed.values, "company-id"), runId: parsed.positionals[0] };
  }
  if (command === "diff") {
    const parsed = parseFlags(rest, new Set(["company-id"]));
    positionalCount(parsed.positionals, 3, command);
    return {
      kind: "diff",
      companyId: optional(parsed.values, "company-id"),
      runId: parsed.positionals[0],
      fromFrameId: parsed.positionals[1],
      toFrameId: parsed.positionals[2],
    };
  }
  if (command === "preview") {
    const parsed = parseFlags(rest, new Set(["company-id", "operation"]));
    positionalCount(parsed.positionals, 2, command);
    const operation = required(parsed.values, "operation");
    if (!(["rewind", "fork", "replay"] as const).includes(operation as "rewind" | "fork" | "replay")) {
      throw usageError("--operation must be rewind, fork, or replay");
    }
    return {
      kind: "preview",
      companyId: optional(parsed.values, "company-id"),
      runId: parsed.positionals[0],
      frameId: parsed.positionals[1],
      operation: operation as "rewind" | "fork" | "replay",
    };
  }
  if (command === "rewind" || command === "replay") {
    const parsed = parseFlags(rest, new Set(["company-id"]));
    positionalCount(parsed.positionals, 2, command);
    return {
      kind: "frame_operation",
      companyId: optional(parsed.values, "company-id"),
      runId: parsed.positionals[0],
      frameId: parsed.positionals[1],
      operation: command,
    };
  }
  if (command === "steer") {
    const parsed = parseFlags(rest, new Set(["company-id", "text"]));
    positionalCount(parsed.positionals, 1, command);
    return {
      kind: "steer",
      companyId: optional(parsed.values, "company-id"),
      runId: parsed.positionals[0],
      text: required(parsed.values, "text"),
      confirm: parsed.booleans.has("confirm"),
    };
  }
  if (command === "prepare-fork") {
    const parsed = parseFlags(rest, new Set(["company-id", "source-checkpoint-id", "branches"]));
    positionalCount(parsed.positionals, 2, command);
    return {
      kind: "prepare_fork",
      companyId: optional(parsed.values, "company-id"),
      runId: parsed.positionals[0],
      frameId: parsed.positionals[1],
      sourceCheckpointId: required(parsed.values, "source-checkpoint-id"),
      branches: parseBranches(required(parsed.values, "branches")),
      confirm: parsed.booleans.has("confirm"),
    };
  }
  if (command === "select-winner") {
    const parsed = parseFlags(rest, new Set(["company-id", "rationale"]));
    positionalCount(parsed.positionals, 2, command);
    return {
      kind: "select_winner",
      companyId: optional(parsed.values, "company-id"),
      forkId: parsed.positionals[0],
      winnerBranchId: parsed.positionals[1],
      rationale: required(parsed.values, "rationale"),
      confirm: parsed.booleans.has("confirm"),
    };
  }
  throw usageError(`unknown command ${rawCommand}`);
}

type CompanyOsTools = ReturnType<typeof createCompanyOsToolHandlers>;

export interface CliAuthService {
  login(input?: CliLoginInput): Promise<Record<string, unknown>>;
  loginDevice(input?: CliLoginInput): Promise<Record<string, unknown>>;
  status(): Promise<Record<string, unknown>>;
  logout(): Promise<Record<string, unknown>>;
  access(): Promise<{ accessToken: string; apiBase: string; companyId: string; principal: string }>;
}

function defaultCliAuth(openBrowser = true): CliAuthService {
  return new CompanyOsCliAuth({
    credentialStore: new SystemKeychainCredentialStore(),
    browserAuthorization: new LoopbackBrowserAuthorization({
      openBrowser,
      onAuthorizationUrl: (url) => process.stderr.write(`Open this URL to authorize Company OS CLI:\n${url}\n`),
    }),
    onDeviceCode: (verificationUrl, userCode) => {
      process.stderr.write(`Open ${verificationUrl} and enter code ${userCode}\n`);
    },
  });
}

export async function executeCli(
  command: CompanyOsCliCommand,
  client?: CompanyOsMcpClient,
  auth?: CliAuthService,
): Promise<unknown> {
  if (command.kind === "help") return helpText();
  const authService = auth ?? defaultCliAuth(command.kind === "login" ? command.openBrowser : true);
  if (command.kind === "login") {
    const input = { consoleUrl: command.consoleUrl, company: command.company, scopes: command.scopes };
    return command.device ? authService.loginDevice(input) : authService.login(input);
  }
  if (command.kind === "auth_status") return authService.status();
  if (command.kind === "logout") return authService.logout();
  if (command.kind === "company_use") return authService.login({ company: command.company });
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
  let resolvedClient = client;
  if (!resolvedClient) {
    const configured = resolveConfig();
    if (configured.bearerToken || configured.principalToken) {
      resolvedClient = new CompanyOsMcpClient();
    } else {
      const access = await authService.access();
      resolvedClient = new CompanyOsMcpClient({
        apiBase: access.apiBase,
        bearerToken: access.accessToken,
        principalToken: access.accessToken,
        principalCompanyId: access.companyId,
        defaultCompanyId: access.companyId,
        actor: access.principal,
      });
    }
  }
  const tools = createCompanyOsToolHandlers(resolvedClient) as CompanyOsTools;
  switch (command.kind) {
    case "company_list":
      return tools.company_os_list_companies();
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
      return tools.company_os_workflow_frame_timeline({ company_id: command.companyId, run_id: command.runId });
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

export function helpText(): string {
  return `Company OS operator CLI (server-authoritative JSON façade)

Usage:
  company-os login [--console-url URL] [--company ID] [--scopes CSV] [--device] [--no-open]
  company-os status
  company-os logout
  company-os company list
  company-os company use ID_OR_SLUG
  companyos connect codex|claude [--project-dir PATH] [--install-dir PATH] [--api-base URL] [--open]
  companyos connect codex|claude --no-start  # generate host config only
  company-os vocabulary
  company-os utilities
  company-os doctor|operator-status|usage|cost|mcp|stats [--company-id ID] [--limit N]
  company-os context --run-id RUN_ID [--company-id ID]
  company-os ps [--company-id ID] [--task-id ID] [--status STATE] [--limit N] [--offset N]
  company-os inspect RUN_ID [--company-id ID]
  company-os what RUN_ID [--company-id ID]
  company-os why RUN_ID [--company-id ID]
  company-os timeline RUN_ID [--company-id ID]
  company-os diff RUN_ID FROM_FRAME_ID TO_FRAME_ID [--company-id ID]
  company-os preview RUN_ID FRAME_ID --operation rewind|fork|replay [--company-id ID]
  company-os rewind RUN_ID FRAME_ID [--company-id ID]
  company-os replay RUN_ID FRAME_ID [--company-id ID]
  company-os steer RUN_ID --text TEXT [--company-id ID] [--confirm]
  company-os prepare-fork RUN_ID FRAME_ID --source-checkpoint-id ID --branches JSON --confirm
  company-os select-winner FORK_ID WINNER_BRANCH_ID --rationale TEXT --confirm

Read commands return the canonical Company OS payload unchanged. Mutating
commands remain subject to the existing API principal, idempotency, spend,
settlement, and Gate checks; --confirm is not an approval by itself.`;
}

function errorPayload(error: unknown): Record<string, unknown> {
  if (error instanceof ApprovalRequiredError) return { error: "approval_required", message: error.message };
  if (error instanceof CompanyOsMcpApiError) {
    return { error: "company_os_api_error", status: error.status, message: error.message, body: error.body };
  }
  return { error: "company_os_cli_error", message: error instanceof Error ? error.message : String(error) };
}

export async function main(
  argv = process.argv.slice(2),
  io: { stdout?: (text: string) => void; stderr?: (text: string) => void } = {},
): Promise<number> {
  const stdout = io.stdout ?? ((text: string) => process.stdout.write(text));
  const stderr = io.stderr ?? ((text: string) => process.stderr.write(text));
  try {
    const command = parseCliArgs(argv);
    const value = await executeCli(command);
    stdout(`${typeof value === "string" ? value : JSON.stringify(value, null, 2)}\n`);
    return 0;
  } catch (error) {
    stderr(`${JSON.stringify(errorPayload(error), null, 2)}\n`);
    return 1;
  }
}
