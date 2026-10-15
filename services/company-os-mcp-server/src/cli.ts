import { readFileSync, statSync } from "node:fs";

import {
  ApprovalRequiredError,
  CompanyOsMcpApiError,
  CompanyOsMcpClient,
  createCompanyOsToolHandlers,
  PlannedMutationError,
  type JsonObject,
  type JsonValue,
} from "./client.js";
import { bootstrapCompanion } from "./bootstrap.js";
import { COMPANY_OS_HOSTS, connectCompanyOsHost, isCompanyOsHost, type CompanyOsHost } from "./integration.js";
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
import { zshCompletionScript } from "./cli-completions.js";
import { extractOutputMode, renderQuiet, renderTable } from "./cli-render.js";
import { executeMcpCommand, mcpExitCode, parseMcpArgs, renderMcpResult, type McpCliCommand } from "./mcp-cli.js";
import { executeActionCli } from "./action-cli.js";

export type { CliAuthService } from "./cli-client.js";

type StringFlags = Record<string, string | undefined>;
type OperatorUtility = "doctor" | "status" | "usage" | "cost" | "mcp" | "context" | "stats";

export type CompanyOsCliCommand =
  | { kind: "help" }
  | { kind: "mcp"; command: McpCliCommand }
  | { kind: "chat"; threadId?: string }
  | {
      kind: "login";
      consoleUrl?: string;
      company?: string;
      force: boolean;
      device: boolean;
      openBrowser: boolean;
    }
  | { kind: "auth_status" }
  | { kind: "logout" }
  | { kind: "company_list" }
  | { kind: "company_use"; company: string }
  | { kind: "document_profile_show"; companyId?: string; section: "profile" | "invoice_format" }
  | {
      kind: "document_profile_set";
      companyId?: string;
      section: "profile" | "invoice_format";
      file: string;
      confirm: boolean;
      dryRun?: true;
    }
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
  | { kind: "connect_omp"; agentDir?: string }
  | {
      kind: "setup";
      agents?: string;
      apiBase?: string;
      authHome?: string;
      yes: boolean;
      dryRun: boolean;
    }
  | { kind: "completions"; shell: "zsh" }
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
      kind: "memory_search";
      companyId?: string;
      query?: string;
      scope?: string;
      latestOnly: boolean;
      artifactType?: string;
    }
  | {
      kind: "task_list";
      companyId?: string;
      state?: string;
      agent?: string;
      limit?: number;
      offset?: number;
    }
  | { kind: "task_show"; companyId?: string; taskId: string }
  | { kind: "task_assign"; companyId?: string; taskId: string; agent: string; confirm: boolean; dryRun?: true }
  | {
      kind: "task_create";
      companyId?: string;
      title: string;
      specification?: string;
      ownerPersona?: string;
      priority?: number;
      confirm: boolean;
      dryRun?: true;
      idempotencyKey?: string;
    }
  | { kind: "task_events"; companyId?: string; taskId: string; afterSeq?: number; limit?: number }
  | {
      kind: "task_run";
      companyId?: string;
      taskId: string;
      prompt?: string;
      skillSlug?: string;
      riskLevel?: string;
      backend?: string;
      workerLane?: string;
      resumeIfStale: boolean;
      watch: boolean;
      confirm: boolean;
      dryRun?: true;
      idempotencyKey: string;
    }
  | { kind: "task_cancel"; companyId?: string; taskId: string; reason?: string; confirm: boolean; dryRun?: true }
  | {
      kind: "run_events";
      companyId?: string;
      runId: string;
      afterSeq?: number;
      throughSeq?: number;
      limit?: number;
      follow: boolean;
      pollMs?: number;
    }
  | {
      kind: "run_pause";
      companyId?: string;
      runId: string;
      reason?: string;
      holdMs?: number;
      confirm: boolean;
      dryRun?: true;
      idempotencyKey?: string;
    }
  | {
      kind: "run_resume";
      companyId?: string;
      runId: string;
      reason?: string;
      confirm: boolean;
      dryRun?: true;
      idempotencyKey?: string;
    }
  | {
      kind: "approval_list";
      companyId?: string;
      status?: string;
      limit?: number;
      offset?: number;
    }
  | {
      kind: "approval_decide";
      companyId?: string;
      approvalId: string;
      decision: "approved" | "rejected";
      reason?: string;
      confirm: boolean;
      dryRun?: true;
    }
  | { kind: "approval_show"; companyId?: string; approvalId: string }
  | { kind: "receipt_list"; companyId?: string }
  | { kind: "receipt_show"; companyId?: string; receiptId: string }
  | { kind: "receipt_verify"; companyId?: string; receiptId: string }
  | { kind: "verify_task"; companyId?: string; taskId: string }
  | { kind: "verify_run"; companyId?: string; runId: string }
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
      dryRun?: true;
    }
  | {
      kind: "prepare_fork";
      companyId?: string;
      runId: string;
      frameId: string;
      sourceCheckpointId: string;
      branches: Array<{ label: string; workspace_slug: string; budget_scope: string }>;
      confirm: boolean;
      dryRun?: true;
    }
  | {
      kind: "select_winner";
      companyId?: string;
      forkId: string;
      winnerBranchId: string;
      rationale: string;
      confirm: boolean;
      dryRun?: true;
    };

const BOOLEAN_OPTIONS = new Set(["confirm", "device", "dry-run", "follow", "force", "help", "latest-only", "no-open", "no-start", "open", "quiet", "resume-if-stale", "table", "watch", "yes"]);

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

const MAX_HOLD_MS = 7 * 24 * 60 * 60 * 1_000;

function holdDuration(values: StringFlags): number | undefined {
  const raw = optional(values, "for");
  if (raw === undefined) return undefined;
  const match = /^(\d+)(m|h|d)$/.exec(raw);
  if (!match) throw usageError("--for must look like 30m, 2h, or 3d");
  const unit = match[2] === "m" ? 60_000 : match[2] === "h" ? 3_600_000 : 86_400_000;
  const ms = Number(match[1]) * unit;
  if (!Number.isSafeInteger(ms) || ms <= 0 || ms > MAX_HOLD_MS) {
    throw usageError("--for must be a positive hold of at most 7d");
  }
  return ms;
}

export function parseCliArgs(argv: string[]): CompanyOsCliCommand {
  if (argv.length === 0 || argv[0] === "--help" || argv[0] === "-h") return { kind: "help" };
  if (argv[0] === "help") return argv[1] === "mcp"
    ? { kind: "mcp", command: parseMcpArgs(["help", ...argv.slice(2)]) }
    : { kind: "help" };
  const [rawCommand, ...rest] = argv;
  const command = rawCommand.replaceAll("_", "-").toLowerCase();
  // `--help` after a command prints help and runs nothing: parseFlags accepts
  // it as a boolean, so `login --help` used to start a browser login. `mcp`
  // keeps its own per-command help.
  if (command !== "mcp" && rest.some((token) => token === "--help" || token === "--help=true" || token === "-h")) {
    return { kind: "help" };
  }
  if (command === "login") {
    const parsed = parseFlags(rest, new Set(["console-url", "company"]));
    positionalCount(parsed.positionals, 0, command);
    return {
      kind: "login",
      consoleUrl: optional(parsed.values, "console-url"),
      company: optional(parsed.values, "company"),
      force: parsed.booleans.has("force"),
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
  if (command === "chat") {
    const parsed = parseFlags(rest, new Set(["thread-id"]));
    if (parsed.booleans.size > 0) {
      throw usageError(`chat does not accept --${parsed.booleans.values().next().value}`);
    }
    positionalCount(parsed.positionals, 0, command);
    return { kind: "chat", threadId: optional(parsed.values, "thread-id") };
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
    if (subcommand === "profile" || subcommand === "invoice-format") {
      const section = subcommand === "profile" ? "profile" : "invoice_format";
      const [rawAction, ...actionTokens] = tokens;
      const action = rawAction?.replaceAll("_", "-").toLowerCase();
      if (action === "show") {
        const parsed = parseFlags(actionTokens, new Set(["company-id"]));
        positionalCount(parsed.positionals, 0, `company ${subcommand} show`);
        return { kind: "document_profile_show", companyId: optional(parsed.values, "company-id"), section };
      }
      if (action === "set") {
        const parsed = parseFlags(actionTokens, new Set(["company-id", "file"]));
        positionalCount(parsed.positionals, 0, `company ${subcommand} set`);
        return {
          kind: "document_profile_set",
          companyId: optional(parsed.values, "company-id"),
          section,
          file: required(parsed.values, "file"),
          confirm: parsed.booleans.has("confirm"),
          ...(parsed.booleans.has("dry-run") ? { dryRun: true as const } : {}),
        };
      }
      throw usageError(`company ${subcommand} expects show or set`);
    }
    throw usageError("company expects list, use, profile, or invoice-format");
  }
  if (command === "connect") {
    if (rest[0]?.toLowerCase() === "omp") {
      const parsed = parseFlags(rest.slice(1), new Set(["agent-dir"]));
      positionalCount(parsed.positionals, 0, "connect omp");
      if (parsed.booleans.size) throw usageError("connect omp does not accept boolean options");
      return { kind: "connect_omp", agentDir: optional(parsed.values, "agent-dir") };
    }
    const parsed = parseFlags(rest, new Set(["project-dir", "api-base", "install-dir", "installer"]));
    positionalCount(parsed.positionals, 1, command);
    const host = parsed.positionals[0].toLowerCase();
    if (!isCompanyOsHost(host)) {
      throw usageError(`connect host must be one of ${COMPANY_OS_HOSTS.join(", ")}`);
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
  if (command === "setup") {
    const parsed = parseFlags(rest, new Set(["agents", "api-base", "hsmii-home"]));
    positionalCount(parsed.positionals, 0, command);
    return {
      kind: "setup",
      agents: optional(parsed.values, "agents"),
      apiBase: optional(parsed.values, "api-base"),
      authHome: optional(parsed.values, "hsmii-home"),
      yes: parsed.booleans.has("yes"),
      dryRun: parsed.booleans.has("dry-run"),
    };
  }
  if (command === "completions") {
    const parsed = parseFlags(rest, new Set());
    positionalCount(parsed.positionals, 1, command);
    if (parsed.positionals[0].toLowerCase() !== "zsh") {
      throw usageError("completions currently supports zsh only");
    }
    return { kind: "completions", shell: "zsh" };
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
  if (command === "mcp") {
    return { kind: "mcp", command: parseMcpArgs(rest) };
  }
  if (["doctor", "operator-status", "usage", "cost", "context", "stats"].includes(command)) {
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
  if (command === "memory") {
    const [rawSubcommand, ...tokens] = rest;
    const subcommand = rawSubcommand?.replaceAll("_", "-").toLowerCase();
    if (subcommand !== "search") throw usageError("memory expects search");
    const parsed = parseFlags(tokens, new Set(["company-id", "scope", "artifact-type"]));
    if (parsed.positionals.length > 1) throw usageError("memory search expects at most one query argument");
    return {
      kind: "memory_search",
      companyId: optional(parsed.values, "company-id"),
      query: parsed.positionals[0]?.trim() || undefined,
      scope: optional(parsed.values, "scope"),
      latestOnly: parsed.booleans.has("latest-only"),
      artifactType: optional(parsed.values, "artifact-type"),
    };
  }
  if (command === "task") {
    const [rawSubcommand, ...tokens] = rest;
    const subcommand = rawSubcommand?.replaceAll("_", "-").toLowerCase();
    if (subcommand === "list") {
      const parsed = parseFlags(tokens, new Set(["company-id", "state", "agent", "limit", "offset"]));
      positionalCount(parsed.positionals, 0, "task list");
      return {
        kind: "task_list",
        companyId: optional(parsed.values, "company-id"),
        state: optional(parsed.values, "state"),
        agent: optional(parsed.values, "agent"),
        limit: integer(parsed.values, "limit", 1, 200),
        offset: integer(parsed.values, "offset", 0, 100_000),
      };
    }
    if (subcommand === "show") {
      const parsed = parseFlags(tokens, new Set(["company-id"]));
      positionalCount(parsed.positionals, 1, "task show");
      return {
        kind: "task_show",
        companyId: optional(parsed.values, "company-id"),
        taskId: parsed.positionals[0],
      };
    }
    if (subcommand === "assign") {
      const parsed = parseFlags(tokens, new Set(["company-id", "agent"]));
      positionalCount(parsed.positionals, 1, "task assign");
      return {
        kind: "task_assign",
        companyId: optional(parsed.values, "company-id"),
        taskId: parsed.positionals[0],
        agent: required(parsed.values, "agent"),
        confirm: parsed.booleans.has("confirm"),
      ...(parsed.booleans.has("dry-run") ? { dryRun: true as const } : {}),
      };
    }
    if (subcommand === "create") {
      const parsed = parseFlags(tokens, new Set(["company-id", "title", "specification", "owner", "priority", "idempotency-key"]));
      positionalCount(parsed.positionals, 0, "task create");
      return {
        kind: "task_create",
        companyId: optional(parsed.values, "company-id"),
        title: required(parsed.values, "title"),
        specification: optional(parsed.values, "specification"),
        ownerPersona: optional(parsed.values, "owner"),
        priority: integer(parsed.values, "priority", 0, 100),
        confirm: parsed.booleans.has("confirm"),
      ...(parsed.booleans.has("dry-run") ? { dryRun: true as const } : {}),
        ...(optional(parsed.values, "idempotency-key") !== undefined
          ? { idempotencyKey: optional(parsed.values, "idempotency-key") }
          : {}),
      };
    }
    if (subcommand === "events") {
      const parsed = parseFlags(tokens, new Set(["company-id", "after-seq", "limit"]));
      positionalCount(parsed.positionals, 1, "task events");
      return {
        kind: "task_events",
        companyId: optional(parsed.values, "company-id"),
        taskId: parsed.positionals[0],
        afterSeq: integer(parsed.values, "after-seq", 0, Number.MAX_SAFE_INTEGER),
        limit: integer(parsed.values, "limit", 1, 200),
      };
    }
    if (subcommand === "run") {
      const parsed = parseFlags(tokens, new Set(["company-id", "prompt", "skill", "risk", "backend", "worker-lane", "idempotency-key"]));
      positionalCount(parsed.positionals, 1, "task run");
      return {
        kind: "task_run",
        companyId: optional(parsed.values, "company-id"),
        taskId: parsed.positionals[0],
        prompt: optional(parsed.values, "prompt"),
        skillSlug: optional(parsed.values, "skill"),
        riskLevel: optional(parsed.values, "risk"),
        backend: optional(parsed.values, "backend"),
        workerLane: optional(parsed.values, "worker-lane"),
        resumeIfStale: parsed.booleans.has("resume-if-stale"),
        watch: parsed.booleans.has("watch"),
        confirm: parsed.booleans.has("confirm"),
        ...(parsed.booleans.has("dry-run") ? { dryRun: true as const } : {}),
        idempotencyKey: required(parsed.values, "idempotency-key"),
      };
    }
    if (subcommand === "cancel") {
      const parsed = parseFlags(tokens, new Set(["company-id", "reason"]));
      positionalCount(parsed.positionals, 1, "task cancel");
      return {
        kind: "task_cancel",
        companyId: optional(parsed.values, "company-id"),
        taskId: parsed.positionals[0],
        reason: optional(parsed.values, "reason"),
        confirm: parsed.booleans.has("confirm"),
      ...(parsed.booleans.has("dry-run") ? { dryRun: true as const } : {}),
      };
    }
    throw usageError("task expects list, show, assign, create, events, run, or cancel");
  }
  if (command === "run") {
    const [rawSubcommand, ...tokens] = rest;
    const subcommand = rawSubcommand?.replaceAll("_", "-").toLowerCase();
    if (subcommand !== "pause" && subcommand !== "resume") {
      throw usageError("run expects pause or resume");
    }
    const parsed = parseFlags(
      tokens,
      subcommand === "pause"
        ? new Set(["company-id", "reason", "for", "idempotency-key"])
        : new Set(["company-id", "reason", "idempotency-key"]),
    );
    positionalCount(parsed.positionals, 1, `run ${subcommand}`);
    const shared = {
      companyId: optional(parsed.values, "company-id"),
      runId: parsed.positionals[0],
      reason: optional(parsed.values, "reason"),
      confirm: parsed.booleans.has("confirm"),
      ...(parsed.booleans.has("dry-run") ? { dryRun: true as const } : {}),
      ...(optional(parsed.values, "idempotency-key") !== undefined
        ? { idempotencyKey: optional(parsed.values, "idempotency-key") }
        : {}),
    };
    if (subcommand === "pause") {
      const holdMs = holdDuration(parsed.values);
      return { kind: "run_pause", ...shared, ...(holdMs !== undefined ? { holdMs } : {}) };
    }
    return { kind: "run_resume", ...shared };
  }
  if (command === "events") {
    const parsed = parseFlags(rest, new Set(["company-id", "after-seq", "through-seq", "limit", "poll-ms"]));
    positionalCount(parsed.positionals, 1, command);
    const throughSeq = integer(parsed.values, "through-seq", 0, Number.MAX_SAFE_INTEGER);
    const follow = parsed.booleans.has("follow");
    if (follow && throughSeq !== undefined) {
      throw new Error("--through-seq cannot be combined with --follow");
    }
    const limit = integer(parsed.values, "limit", 0, 200);
    if (follow && limit === 0) {
      throw new Error("--limit 0 cannot be combined with --follow");
    }
    return {
      kind: "run_events",
      companyId: optional(parsed.values, "company-id"),
      runId: parsed.positionals[0],
      afterSeq: integer(parsed.values, "after-seq", 0, Number.MAX_SAFE_INTEGER),
      throughSeq,
      limit,
      follow,
      pollMs: integer(parsed.values, "poll-ms", 100, 60_000),
    };
  }
  if (command === "approvals") {
    const parsed = parseFlags(rest, new Set(["company-id", "status", "limit", "offset"]));
    positionalCount(parsed.positionals, 0, command);
    return {
      kind: "approval_list",
      companyId: optional(parsed.values, "company-id"),
      status: optional(parsed.values, "status"),
      limit: integer(parsed.values, "limit", 1, 200),
      offset: integer(parsed.values, "offset", 0, 10_000),
    };
  }
  if (command === "approval") {
    const [rawSubcommand, ...tokens] = rest;
    const subcommand = rawSubcommand?.replaceAll("_", "-").toLowerCase();
    if (subcommand === "show") {
      const parsed = parseFlags(tokens, new Set(["company-id"]));
      positionalCount(parsed.positionals, 1, "approval show");
      return {
        kind: "approval_show",
        companyId: optional(parsed.values, "company-id"),
        approvalId: parsed.positionals[0],
      };
    }
    if (!subcommand || !["decide", "approve", "reject"].includes(subcommand)) {
      throw usageError("approval expects show, decide, approve, or reject");
    }
    const parsed = parseFlags(tokens, new Set(["company-id", "decision", "reason"]));
    positionalCount(parsed.positionals, 1, `approval ${subcommand}`);
    const decision = subcommand === "approve"
      ? "approved"
      : subcommand === "reject"
        ? "rejected"
        : required(parsed.values, "decision").toLowerCase();
    if (decision !== "approved" && decision !== "rejected") {
      throw usageError("--decision must be approved or rejected");
    }
    return {
      kind: "approval_decide",
      companyId: optional(parsed.values, "company-id"),
      approvalId: parsed.positionals[0],
      decision,
      reason: optional(parsed.values, "reason"),
      confirm: parsed.booleans.has("confirm"),
      ...(parsed.booleans.has("dry-run") ? { dryRun: true as const } : {}),
    };
  }
  if (command === "receipt") {
    const [rawSubcommand, ...tokens] = rest;
    const subcommand = rawSubcommand?.replaceAll("_", "-").toLowerCase();
    if (subcommand === "list") {
      const parsed = parseFlags(tokens, new Set(["company-id"]));
      positionalCount(parsed.positionals, 0, "receipt list");
      return { kind: "receipt_list", companyId: optional(parsed.values, "company-id") };
    }
    if (subcommand === "show" || subcommand === "verify") {
      const parsed = parseFlags(tokens, new Set(["company-id"]));
      positionalCount(parsed.positionals, 1, `receipt ${subcommand}`);
      return {
        kind: subcommand === "show" ? "receipt_show" : "receipt_verify",
        companyId: optional(parsed.values, "company-id"),
        receiptId: parsed.positionals[0],
      };
    }
    throw usageError("receipt expects list, show, or verify");
  }
  if (command === "verify") {
    const [rawSubject, ...tokens] = rest;
    const subject = rawSubject?.replaceAll("_", "-").toLowerCase();
    if (subject !== "task" && subject !== "run") throw usageError("verify expects task or run");
    const parsed = parseFlags(tokens, new Set(["company-id"]));
    positionalCount(parsed.positionals, 1, `verify ${subject}`);
    return subject === "task"
      ? {
          kind: "verify_task",
          companyId: optional(parsed.values, "company-id"),
          taskId: parsed.positionals[0],
        }
      : {
          kind: "verify_run",
          companyId: optional(parsed.values, "company-id"),
          runId: parsed.positionals[0],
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
      ...(parsed.booleans.has("dry-run") ? { dryRun: true as const } : {}),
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
      ...(parsed.booleans.has("dry-run") ? { dryRun: true as const } : {}),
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
      ...(parsed.booleans.has("dry-run") ? { dryRun: true as const } : {}),
    };
  }
  throw usageError(`unknown command ${rawCommand}`);
}

type CompanyOsTools = ReturnType<typeof createCompanyOsToolHandlers>;

const DOCUMENT_PROFILE_SCHEMA = "company_os.document_brand_profile.v1";
const INVOICE_FORMAT_SCHEMA = "company_os.invoice_format.v1";
const MAX_DOCUMENT_PROFILE_FILE_BYTES = 128 * 1024;

function asJsonObject(value: unknown): JsonObject | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as JsonObject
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
    throw new Error(`cannot read document profile file ${resolvedPath}: ${error instanceof Error ? error.message : String(error)}`);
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
    throw new Error(`cannot read document profile file ${resolvedPath}: ${error instanceof Error ? error.message : String(error)}`);
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    throw new Error(`document profile file is not valid JSON: ${error instanceof Error ? error.message : String(error)}`);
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
    if (!invoiceFormat) throw new Error("document profile must contain object field invoice_format");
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
  if (!isJsonValue(current)) throw new Error("Company OS document profile response was not valid JSON");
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
  if (command.kind === "help") return helpText();
  if (command.kind === "completions") return zshCompletionScript();
  const authService = auth ?? defaultCliAuth(command.kind === "login" ? command.openBrowser : true);
  if (command.kind === "mcp") {
    if (command.command.kind === "connect") {
      return executeCli(parseCliArgs(["connect", ...command.command.args]), client, authService);
    }
    return executeMcpCommand(command.command, { auth: authService, client });
  }
  if (command.kind === "login") {
    const input = { consoleUrl: command.consoleUrl, company: command.company, force: command.force };
    return command.device ? authService.loginDevice(input) : authService.login(input);
  }
  if (command.kind === "auth_status") return authService.status();
  if (command.kind === "logout") return authService.logout();
  if (command.kind === "chat") throw new Error("Terminal chat must be started by the Company OS CLI host");
  if (command.kind === "company_use") return authService.login({ company: command.company });
  if (command.kind === "connect_omp") return connectCompanyOsOmp({ auth: authService, agentDir: command.agentDir });
  if (command.kind === "setup") {
    if (!command.yes && !command.dryRun) {
      throw usageError("setup writes your agents' MCP configs; run it in a terminal to review first, or pass --yes (or --dry-run)");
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
  if ("dryRun" in command && command.dryRun) {
    // planMutations turns every non-GET into PlannedMutationError inside the
    // client, so the real handler path runs (including authoritative
    // pre-reads) while the mutation itself is captured instead of sent.
    resolvedClient.planMutations = true;
    try {
      return await dispatchCommand({ ...command, confirm: true }, tools);
    } catch (error) {
      if (error instanceof PlannedMutationError) {
        return { dry_run: true, planned_request: error.plan };
      }
      throw error;
    } finally {
      resolvedClient.planMutations = false;
    }
  }
  return dispatchCommand(command, tools);
}

async function dispatchCommand(command: CompanyOsCliCommand, tools: CompanyOsTools): Promise<unknown> {
  switch (command.kind) {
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
      return tools.company_os_list_receipts({ company_id: command.companyId });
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

type RunEventsCommand = Extract<CompanyOsCliCommand, { kind: "run_events" }>;
type TaskRunCommand = Extract<CompanyOsCliCommand, { kind: "task_run" }>;

type FollowRunEventsOptions = {
  stdout?: (text: string) => void;
  sleep?: (milliseconds: number) => Promise<void>;
  maxPolls?: number;
};

function objectValue(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : undefined;
}

function emitRunEventPage(value: unknown, stdout: (text: string) => void, previousSeq: number): number {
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
  const sleep = options.sleep ?? ((milliseconds: number) => new Promise((resolve) => setTimeout(resolve, milliseconds)));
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
      const trailing = await executeCli({ ...command, afterSeq, limit, follow: false }, client, auth);
      afterSeq = emitRunEventPage(trailing, stdout, afterSeq);
      return { run_id: command.runId, status: state.status, last_seq: afterSeq };
    }
    await sleep(command.pollMs ?? 1_000);
  }
  throw new Error(`run ${command.runId} did not reach a terminal status within the configured poll bound`);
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

export function helpText(): string {
  return `Company OS operator CLI (server-authoritative JSON façade)

Usage:
  company-os action list | action invoke cockpit.refresh|workspace.start [--json]
  company-os action invoke command.dispatch --operation ID [--company-id ID] [--confirm] [-- ARGS]
  company-os chat [--thread-id ID]          Chat with the authenticated Company OS host in this terminal.
  company-os login [--console-url URL] [--company ID] [--force] [--device] [--no-open]
  company-os status
  company-os logout
  company-os company list
  company-os company use ID_OR_SLUG
  company-os company profile show [--company-id ID]
  company-os company profile set --file PROFILE.json [--company-id ID] [--confirm]
  company-os company invoice-format show [--company-id ID]
  company-os company invoice-format set --file PROFILE_OR_INVOICE_FORMAT.json [--company-id ID] [--confirm]
  companyos setup  # guided: register company-os with the coding agents installed for this user
  companyos setup --yes|--dry-run [--agents detected|all|claude-code,claude-desktop,codex,cursor,gemini,windsurf] [--api-base URL] [--hsmii-home PATH]
  companyos connect claude|codex|cursor|windsurf|gemini|generic [--project-dir PATH] [--install-dir PATH] [--api-base URL] [--open]
  companyos connect omp [--agent-dir PATH]  # fresh CLI session, read-only MCP probe, OMP profile and doctor
  companyos connect claude|codex|cursor|windsurf|gemini|generic --no-start  # generate host config only
                                              # generic prints the mcpServers entry for any other MCP host
  company-os completions zsh
  company-os vocabulary
  company-os utilities
  company-os doctor [--company-id ID] [--limit N]  # client preflight + authoritative server checks; exits nonzero on failure
  companyos mcp [status|doctor|tools|connect|connectors|serve] [--help]
  company-os operator-status|usage|cost|stats [--company-id ID] [--limit N]
  company-os context --run-id RUN_ID [--company-id ID]
  company-os memory search [QUERY] [--scope SCOPE] [--latest-only] [--artifact-type TYPE] [--company-id ID]
  company-os task list [--company-id ID] [--state STATE] [--agent REF] [--limit N] [--offset N]
  company-os task show TASK_ID [--company-id ID]
  company-os task assign TASK_ID --agent REF [--company-id ID] --confirm
  company-os task create --title TEXT [--specification TEXT] [--owner REF] [--priority N] [--idempotency-key KEY] [--company-id ID] [--confirm]
  company-os task events TASK_ID [--after-seq N] [--limit N] [--company-id ID]
  company-os task run TASK_ID [--prompt TEXT] [--skill SLUG] [--risk LEVEL] [--backend NAME] [--worker-lane NAME] --idempotency-key KEY [--resume-if-stale] [--watch] [--company-id ID] [--confirm]
  company-os task cancel TASK_ID [--reason TEXT] [--company-id ID] [--confirm]
  company-os events RUN_ID [--after-seq N] [--through-seq N] [--limit N] [--company-id ID] [--follow] [--poll-ms N]
  company-os run pause RUN_ID [--reason TEXT] [--for 2h] [--idempotency-key KEY] [--company-id ID] --confirm
  company-os run resume RUN_ID [--reason TEXT] [--idempotency-key KEY] [--company-id ID] --confirm
  company-os approvals [--status STATE] [--limit N] [--offset N] [--company-id ID]
  company-os approval show APPROVAL_ID [--company-id ID]
  company-os approval decide APPROVAL_ID --decision approved|rejected [--reason TEXT] [--company-id ID] --confirm
  company-os approval approve|reject APPROVAL_ID [--reason TEXT] [--company-id ID] --confirm
  company-os receipt list [--company-id ID]
  company-os receipt show RECEIPT_ID [--company-id ID]
  company-os receipt verify RECEIPT_ID [--company-id ID]
  company-os verify task TASK_ID [--company-id ID]
  company-os verify run RUN_ID [--company-id ID]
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
settlement, and Gate checks; --confirm is not an approval by itself.
Every mutating command accepts --dry-run: the real handler path runs
(including authoritative pre-reads) but the mutation is printed as a
planned request instead of being sent, and no --confirm is needed.
--idempotency-key is sent as the Idempotency-Key header. Task create accepts
it optionally; task run requires it and binds exact retries to one normalized
execution intent, refusing conflicting reuse with 409.
--table renders list payloads as an aligned table and --quiet prints
only primary ids (one per line); both are projections of the canonical
JSON payload, which stays the default output.`;
}

function errorPayload(error: unknown): Record<string, unknown> {
  if (error instanceof ApprovalRequiredError) return { error: "approval_required", message: error.message };
  if (error instanceof CompanyOsMcpApiError) {
    return { error: "company_os_api_error", status: error.status, message: error.message, body: error.body };
  }
  return { error: "company_os_cli_error", message: error instanceof Error ? error.message : String(error) };
}

async function runSetupInTerminal(
  command: Extract<CompanyOsCliCommand, { kind: "setup" }>,
): Promise<{ ok: boolean }> {
  const { createInterface } = await import("node:readline/promises");
  // Prompts go to stderr so stdout carries only the JSON report.
  const terminal = createInterface({ input: process.stdin, output: process.stderr });
  try {
    return await runInteractiveSetup(
      { ask: (question) => terminal.question(question), write: (text) => process.stderr.write(text) },
      { apiBase: command.apiBase, authHome: command.authHome ?? process.env.HSMII_HOME },
    );
  } finally {
    terminal.close();
  }
}

export async function main(
  argv = process.argv.slice(2),
  io: { stdout?: (text: string) => void; stderr?: (text: string) => void } = {},
): Promise<number> {
  const stdout = io.stdout ?? ((text: string) => process.stdout.write(text));
  const stderr = io.stderr ?? ((text: string) => process.stderr.write(text));
  try {
    if (argv[0] === "action") {
      const value = await executeActionCli(argv.slice(1));
      stdout(`${JSON.stringify(value, null, 2)}\n`);
      return (value as { status?: string }).status === "failed" ? 1 : 0;
    }
    if (argv[0]?.replaceAll("_", "-").toLowerCase() === "chat") {
      const command = parseCliArgs(argv);
      if (command.kind !== "chat") throw new Error("chat command parser returned an invalid command");
      const { client: chatClient, companyId } = await resolveTerminalChatClient(defaultCliAuth());
      const companyName = await verifyTerminalChatCompany(chatClient, companyId);
      return await runTerminalChat(chatClient, companyId, { companyName, threadId: command.threadId });
    }
    const output = argv[0]?.replaceAll("_", "-").toLowerCase() === "mcp"
      ? { argv, mode: "json" as const }
      : extractOutputMode(argv);
    const mode = output.mode;
    const command = parseCliArgs(output.argv);
    if (command.kind === "mcp" && command.command.kind === "serve") {
      // The CLI-bound entrypoint owns the stdio transport. Never print a CLI
      // result to stdout after it attaches: stdout is MCP JSON-RPC only.
      await import("./omp-mcp.js");
      return typeof process.exitCode === "number" ? process.exitCode : 0;
    }
    if (command.kind === "setup") {
      const interactive =
        !command.yes && !command.dryRun && !command.agents && process.stdin.isTTY === true && process.stderr.isTTY === true;
      const report = interactive
        ? await runSetupInTerminal(command)
        : ((await executeCli(command)) as { ok: boolean });
      stdout(`${JSON.stringify(report, null, 2)}\n`);
      return report.ok ? 0 : 1;
    }
    if (command.kind === "utility" && command.utility === "doctor") {
      const report = await runCliDoctor(command);
      stdout(`${JSON.stringify(report, null, 2)}\n`);
      return report.ok ? 0 : 1;
    }
    if (command.kind === "task_run" && command.watch && !command.dryRun) {
      const value = await runTaskAndWatch(command, undefined, { stdout });
      stdout(`${JSON.stringify(value)}\n`);
      return 0;
    }
    if (command.kind === "run_events" && command.follow) {
      const value = await followRunEvents(command, undefined, { stdout });
      stdout(`${JSON.stringify(value)}\n`);
      return 0;
    }
    const value = await executeCli(command);
    if (command.kind === "mcp") {
      stdout(`${renderMcpResult(command.command, value)}\n`);
      return mcpExitCode(command.command, value);
    }
    if (typeof value === "string") {
      stdout(`${value}\n`);
      return 0;
    }
    if (mode === "quiet") {
      const quiet = renderQuiet(value);
      if (quiet) stdout(`${quiet}\n`);
      return 0;
    }
    if (mode === "table") {
      const table = renderTable(value);
      if (table !== null) {
        stdout(`${table}\n`);
        return 0;
      }
    }
    stdout(`${JSON.stringify(value, null, 2)}\n`);
    return 0;
  } catch (error) {
    stderr(`${JSON.stringify(errorPayload(error), null, 2)}\n`);
    return 1;
  }
}
