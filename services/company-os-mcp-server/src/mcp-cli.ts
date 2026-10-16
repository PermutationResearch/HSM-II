import { execFile } from "node:child_process";
import { lstat, readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport } from "@modelcontextprotocol/sdk/client/stdio.js";

import { CompanyOsMcpClient, createCompanyOsToolHandlers } from "./client.js";
import { defaultCliAuth, type CliAuthService } from "./cli-client.js";
import { CLI_READ_TOOLS } from "./cli-mcp-scope.js";
import { COMPANYOS_MCP_STDIO } from "./omp-integration.js";
import { resolveTerminalChatClient, verifyTerminalChatCompany } from "./terminal-chat-client.js";

type Format = "human" | "json" | "quiet";
type ConnectorRead = "list" | "show" | "resources" | "prompts";
type ConnectorAction = "enable" | "disable";

export type McpCliCommand =
  | { kind: "help"; topic?: string }
  | { kind: "status"; companyId?: string; format: Format }
  | { kind: "doctor"; companyId?: string; client?: "omp"; format: Format }
  | { kind: "tools"; companyId?: string; search?: string; format: Format }
  | { kind: "connect"; args: string[] }
  | { kind: "connector_read"; action: ConnectorRead; connectorId?: string; companyId?: string; format: Format }
  | { kind: "connector_lifecycle"; action: ConnectorAction; connectorId: string; companyId?: string; idempotencyKey?: string; format: Format }
  | { kind: "serve" };

type ToolSummary = { name: string; description?: string };
type McpProbe = (companyId: string) => Promise<ToolSummary[]>;
type ExecutionOptions = {
  auth?: CliAuthService;
  client?: CompanyOsMcpClient;
  probe?: McpProbe;
  ompProfile?: () => Promise<string>;
  ompVersion?: () => Promise<string>;
  ompPluginDoctor?: () => Promise<void>;
};
type Check = { id: string; ok: boolean; detail: string };
const execFileAsync = promisify(execFile);

function usageError(message: string): Error {
  return new Error(`${message}\n\n${mcpHelpText()}`);
}

function parsedOptions(tokens: string[], valuesAllowed: readonly string[], booleansAllowed: readonly string[]) {
  const positionals: string[] = [];
  const values = new Map<string, string>();
  const booleans = new Set<string>();
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (!token.startsWith("--")) {
      if (token.startsWith("-")) throw usageError(`unknown option ${token}`);
      positionals.push(token);
      continue;
    }
    const equals = token.indexOf("=");
    const name = token.slice(2, equals < 0 ? undefined : equals);
    if (booleansAllowed.includes(name)) {
      const inline = equals < 0 ? undefined : token.slice(equals + 1);
      if (inline === undefined || inline === "true") booleans.add(name);
      else if (inline !== "false") throw usageError(`--${name} must be true or false`);
      continue;
    }
    if (!valuesAllowed.includes(name)) throw usageError(`unknown option --${name}`);
    const value = equals < 0 ? tokens[++index] : token.slice(equals + 1);
    if (!value || value.startsWith("--")) throw usageError(`--${name} requires a value`);
    values.set(name, value);
  }
  return { positionals, values, booleans };
}

function formatOf(booleans: Set<string>, quietAllowed = false): Format {
  const selected = ["json", "table", "quiet"].filter((name) => booleans.has(name));
  if (selected.length > 1) throw usageError("--json, --table, and --quiet are mutually exclusive");
  if (booleans.has("quiet") && !quietAllowed) throw usageError("--quiet is available for tools and connector lists only");
  return booleans.has("json") ? "json" : booleans.has("quiet") ? "quiet" : "human";
}

function one(positionals: string[], command: string): string {
  if (positionals.length !== 1 || !positionals[0].trim() || positionals[0].length > 256) {
    throw usageError(`${command} requires one connector ID`);
  }
  return positionals[0].trim();
}

export function parseMcpArgs(tokens: string[]): McpCliCommand {
  const [first, second] = tokens;
  const action = first?.startsWith("-") ? undefined : first?.toLowerCase();
  const help = tokens.includes("--help") || tokens.includes("-h") || action === "help";
  if (help) {
    const path = action === "help" ? tokens.slice(1) : tokens.filter((token) => !token.startsWith("-"));
    return { kind: "help", topic: path.join(" ") || undefined };
  }
  if (action === "connect") {
    if (!second || second.startsWith("-")) throw usageError("mcp connect requires a client name");
    const args = tokens.slice(1).filter((token) => token !== "--json");
    return { kind: "connect", args };
  }
  if (action === "serve") {
    if (tokens.length !== 2 || second !== "--stdio") throw usageError("mcp serve requires --stdio");
    return { kind: "serve" };
  }
  if (action === "connectors") {
    const subcommand = second?.toLowerCase() ?? "list";
    const rest = second ? tokens.slice(2) : [];
    if (["list", "show", "resources", "prompts"].includes(subcommand)) {
      const readAction = subcommand as ConnectorRead;
      const parsed = parsedOptions(rest, ["company-id"], readAction === "list" ? ["json", "table", "quiet"] : ["json"]);
      const connectorId = readAction === "list" ? undefined : one(parsed.positionals, `mcp connectors ${readAction}`);
      if (readAction === "list" && parsed.positionals.length) throw usageError("mcp connectors list takes no connector ID");
      return {
        kind: "connector_read", action: readAction, connectorId,
        companyId: parsed.values.get("company-id"), format: formatOf(parsed.booleans, readAction === "list"),
      };
    }
    if (subcommand === "enable" || subcommand === "disable") {
      const parsed = parsedOptions(rest, ["company-id", "idempotency-key"], ["confirm", "json"]);
      const connectorId = one(parsed.positionals, `mcp connectors ${subcommand}`);
      if (!parsed.booleans.has("confirm")) throw usageError(`mcp connectors ${subcommand} requires --confirm`);
      const idempotencyKey = parsed.values.get("idempotency-key")?.trim();
      if (idempotencyKey !== undefined && (idempotencyKey.length === 0 || idempotencyKey.length > 256)) {
        throw usageError("--idempotency-key must contain 1–256 characters");
      }
      return {
        kind: "connector_lifecycle", action: subcommand, connectorId,
        companyId: parsed.values.get("company-id"), idempotencyKey,
        format: formatOf(parsed.booleans),
      };
    }
    throw usageError(`unknown MCP connector command ${subcommand}`);
  }
  if (!action || action === "status" || action === "doctor" || action === "tools") {
    const rest = action ? tokens.slice(1) : tokens;
    const parsed = parsedOptions(rest, ["company-id", "client", "search"], action === "tools" ? ["json", "table", "quiet"] : ["json"]);
    if (parsed.positionals.length) throw usageError(`mcp ${action ?? "status"} takes no positional arguments`);
    if (action !== "doctor" && parsed.values.has("client")) throw usageError("--client is available for mcp doctor only");
    if (action !== "tools" && parsed.values.has("search")) throw usageError("--search is available for mcp tools only");
    if (action === "doctor" && parsed.values.get("client")?.toLowerCase() !== undefined
        && parsed.values.get("client")?.toLowerCase() !== "omp") {
      throw usageError("mcp doctor currently supports --client omp");
    }
    return {
      kind: action === "doctor" ? "doctor" : action === "tools" ? "tools" : "status",
      companyId: parsed.values.get("company-id"),
      ...(action === "doctor" && parsed.values.has("client") ? { client: "omp" as const } : {}),
      ...(action === "tools" ? { search: parsed.values.get("search") } : {}),
      format: formatOf(parsed.booleans, action === "tools"),
    } as McpCliCommand;
  }
  throw usageError(`unknown MCP command ${action}`);
}

const COMMANDS = [
  ["companyos mcp status", "Verify the selected company, host, CLI grant, MCP tools, and connectors"],
  ["companyos mcp doctor [--client omp]", "Show each read-only connection and handshake check"],
  ["companyos mcp tools [--search QUERY]", "List tools the current CLI-bound MCP session actually exposes"],
  ["companyos mcp connect CLIENT", "Configure omp, codex, claude, or another supported client"],
  ["companyos mcp connectors list", "List host-owned connectors and OAuth status"],
  ["companyos mcp connectors show ID", "Inspect one connector's policy and capabilities"],
  ["companyos mcp connectors resources|prompts ID", "Inspect live or stored connector projections"],
  ["companyos mcp connectors enable|disable ID --confirm", "Request a governed change and print its receipt"],
  ["companyos mcp serve --stdio", "Serve read-only CLI-bound tools over MCP stdio"],
] as const;

function optionTable(options: Array<[string, string]>): string {
  const rows = [...options, ["-h, --help", "Show help for this command"] as [string, string]];
  const width = Math.max("Option".length, ...rows.map(([option]) => option.length)) + 2;
  return `  ${"Option".padEnd(width)}Description\n${rows.map(([option, description]) => `  ${option.padEnd(width)}${description}`).join("\n")}`;
}

function commandHelp(title: string, usage: string, options: Array<[string, string]>, description: string): string {
  return `${title}\n\nUSAGE\n  ${usage}\n\nFLAGS\n${optionTable(options)}\n\n${description}`;
}

export function mcpHelpText(topic?: string): string {
  if (topic) {
    const [section, subcommand] = topic.trim().toLowerCase().split(/\s+/);
    if (section === "connect") return commandHelp(
      "Company OS MCP client connection", "companyos mcp connect CLIENT [OPTIONS]", [
        ["--agent-dir PATH", "OMP agent directory (OMP only)"],
        ["--project-dir PATH", "Project configuration directory (other clients)"],
        ["--api-base URL", "Company OS API origin (other clients)"],
        ["--no-start", "Generate configuration without starting a companion"],
        ["--open", "Open the Console after connection"],
        ["--json", "Print the connection result as JSON"],
      ],
      "CLIENT: omp, codex, claude, cursor, windsurf, gemini, or generic. OMP verifies a read-only MCP handshake before writing its profile. Other clients use the existing companyos connect path.",
    );
    if (section === "serve") return commandHelp(
      "Company OS MCP stdio server", "companyos mcp serve --stdio", [
        ["--stdio", "Required MCP JSON-RPC transport on standard input/output"],
      ],
      "Serves the active CLI company's read-only tool scope. A valid CLI session is required. Standard output carries protocol data only.",
    );
    if (section === "status") return commandHelp(
      "Company OS MCP status", "companyos mcp status [--company-id UUID] [--json]", [
        ["--company-id UUID", "Inspect the company bound to the CLI grant"],
        ["--json", "Print the typed status report as JSON"],
      ],
      "Checks the selected company, host, connector projection, and CLI-bound MCP handshake. The command is read-only.",
    );
    if (section === "doctor") return commandHelp(
      "Company OS MCP doctor", "companyos mcp doctor [--client omp] [--company-id UUID] [--json]", [
        ["--client omp", "Check OMP version, plugins, and CLI-bound MCP profile"],
        ["--company-id UUID", "Inspect the company bound to the CLI grant"],
        ["--json", "Print each check and its result as JSON"],
      ],
      "Performs read-only host and MCP initialize/tools/list/tool-call checks. A failed check exits nonzero.",
    );
    if (section === "tools") return commandHelp(
      "Company OS MCP tools", "companyos mcp tools [--search QUERY] [--company-id UUID] [--json|--table|--quiet]", [
        ["--search QUERY", "Filter the tools returned by the live MCP handshake"],
        ["--company-id UUID", "Inspect the company bound to the CLI grant"],
        ["--json", "Print tool metadata as JSON"],
        ["--table", "Print names and descriptions as a table"],
        ["--quiet", "Print tool names only"],
      ],
      "Lists the tools this CLI-bound session actually exposes. It does not infer scope from a static catalog.",
    );
    if (section === "connectors") {
      if (!subcommand) return commandHelp(
        "Company OS outbound MCP connectors", "companyos mcp connectors COMMAND [OPTIONS]", [
          ["--company-id UUID", "Use the company bound to the CLI grant"],
          ["--json", "Print the canonical host response as JSON"],
        ],
        "COMMAND: list, show ID, resources ID, prompts ID, enable ID --confirm, or disable ID --confirm. The host owns connector state and receipts.",
      );
      if (subcommand === "list") return commandHelp(
        "Company OS MCP connectors", "companyos mcp connectors list [--company-id UUID] [--json|--table|--quiet]", [
          ["--company-id UUID", "Use the company bound to the CLI grant"],
          ["--json", "Print the canonical connector projection as JSON"],
          ["--table", "Print connector key, provider, status, and OAuth state"],
          ["--quiet", "Print connector keys only"],
        ],
        "Reads the host's redacted connector state. An empty list means the company has no configured connectors.",
      );
      if (["show", "resources", "prompts"].includes(subcommand)) return commandHelp(
        `Company OS MCP connector ${subcommand}`,
        `companyos mcp connectors ${subcommand} ID [--company-id UUID] [--json]`, [
          ["--company-id UUID", "Use the company bound to the CLI grant"],
          ["--json", "Print the canonical host response as JSON"],
        ],
        subcommand === "show" ? "Shows redacted policy, capabilities, status, and OAuth state." :
          "Reads the host projection. The response identifies a live transport when one is attached.",
      );
      if (subcommand === "enable" || subcommand === "disable") return commandHelp(
        `Company OS MCP connector ${subcommand}`,
        `companyos mcp connectors ${subcommand} ID --confirm [--idempotency-key KEY] [--company-id UUID] [--json]`, [
          ["--confirm", "Required acknowledgement of this CLI request"],
          ["--idempotency-key KEY", "Stable key for a safe retry of the same request"],
          ["--company-id UUID", "Use the company bound to the CLI grant"],
          ["--json", "Print the host decision and receipt as JSON"],
        ],
        "The host rechecks authority and returns a receipt or typed refusal. --confirm never grants authority.",
      );
    }
    throw usageError(`unknown MCP help topic ${topic}`);
  }
  const width = Math.max(...COMMANDS.map(([command]) => command.length));
  return `Company OS MCP\n\nUSAGE\n  companyos mcp [COMMAND] [OPTIONS]\n\nCOMMANDS\n${COMMANDS.map(([command, description]) => `  ${command.padEnd(width)}  ${description}`).join("\n")}\n\nFLAGS\n${optionTable([
    ["--company-id UUID", "Select the company bound to the active CLI grant"],
    ["--json", "Print the host result as JSON"],
    ["--table", "Show rows as a table where supported"],
    ["--quiet", "Print tool names or connector keys only"],
  ])}\n\nThe Company OS host remains authoritative for company grants, connector actions, and receipts.\n\nSTART HERE\n  companyos login\n  companyos mcp doctor\n  companyos mcp connect omp\n  companyos tui`;
}

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown> : {};
}

function detail(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function connectorRows(value: unknown): Array<Record<string, unknown>> {
  const rows = record(value).connectors;
  return Array.isArray(rows) ? rows.map(record) : [];
}

async function context(command: { companyId?: string }, options: ExecutionOptions) {
  if (options.client) {
    const companyId = options.client.requireCompanyId(command.companyId);
    return { client: options.client, companyId, principal: options.client.actor, scopes: [] as string[] };
  }
  const resolved = await resolveTerminalChatClient(options.auth ?? defaultCliAuth(false), process.env, { requireCliSession: true });
  const companyId = resolved.client.requireCompanyId(command.companyId);
  return { client: resolved.client, companyId, principal: resolved.session?.principal ?? resolved.client.actor, scopes: resolved.session?.scopes ?? [] };
}

/** Probe the same CLI-bound stdio server installed for OMP, using a real MCP handshake. */
export async function inspectCliBoundMcp(companyId: string): Promise<ToolSummary[]> {
  const transport = new StdioClientTransport({
    command: COMPANYOS_MCP_STDIO.command, args: [...COMPANYOS_MCP_STDIO.args], stderr: "pipe",
  });
  const client = new Client({ name: "companyos-mcp-doctor", version: "1.0.0" });
  // The child explains its own exit on stderr (for example an HTTP 404 from a
  // host that predates this CLI); keep it so a failure is not just "closed".
  let childStderr = "";
  transport.stderr?.on("data", (chunk: Buffer | string) => { childStderr = `${childStderr}${chunk.toString()}`.slice(-4_000); });
  try {
    await client.connect(transport);
    const listed = await client.listTools();
    verifyCliReadOnlyTools(listed.tools);
    for (const [name, args] of [
      ["company_os_health", {}],
      ["company_os_get_company", { company_id: companyId }],
    ] as const) {
      const result = await client.callTool({ name, arguments: args });
      if (result.isError) throw new Error(`${name} was refused by the Company OS host`);
    }
    return listed.tools.map((tool) => ({ name: tool.name, description: tool.description }));
  } catch (error) {
    throw withChildReason(error, childStderr);
  } finally {
    await client.close();
  }
}

/** Attach the MCP server's last stderr line to a handshake failure. */
export function withChildReason(error: unknown, stderr: string): Error {
  const reason = stderr.split(/\r?\n/).map((line) => line.trim()).filter(Boolean).at(-1);
  const message = detail(error);
  if (!reason || message.includes(reason)) return error instanceof Error ? error : new Error(message);
  return new Error(`${message} (server: ${reason})`);
}

function verifyCliReadOnlyTools(tools: ToolSummary[]): void {
  const names = new Set(tools.map((tool) => tool.name));
  if (!names.has("company_os_health") || !names.has("company_os_get_company")) {
    throw new Error("CLI-bound MCP tool scope is missing verification tools");
  }
  const unexpected = [...names].filter((name) => !CLI_READ_TOOLS.has(name));
  if (unexpected.length) throw new Error(`MCP tool outside the CLI read-only scope: ${unexpected.join(", ")}`);
}

async function inspectOmpProfile(): Promise<string> {
  const path = join(process.env.PI_CODING_AGENT_DIR ?? join(homedir(), ".omp", "agent"), "mcp.json");
  let raw: string;
  try {
    const stat = await lstat(path);
    if (!stat.isFile() || stat.isSymbolicLink()) throw new Error("profile is not a regular file");
    raw = await readFile(path, "utf8");
  } catch (error) {
    throw new Error(`OMP company-os profile is unavailable at ${path}: ${detail(error)}`);
  }
  let profile: Record<string, unknown>;
  try {
    profile = record(JSON.parse(raw));
  } catch (error) {
    throw new Error(`OMP MCP profile is invalid JSON at ${path}: ${detail(error)}`);
  }
  const server = record(record(profile.mcpServers)["company-os"]);
  const args = server.args;
  if (server.type !== COMPANYOS_MCP_STDIO.type || server.command !== COMPANYOS_MCP_STDIO.command
      || !Array.isArray(args) || args.length !== COMPANYOS_MCP_STDIO.args.length
      || !COMPANYOS_MCP_STDIO.args.every((arg, index) => args[index] === arg)) {
    throw new Error(`OMP company-os profile is missing or stale at ${path}; run companyos mcp connect omp`);
  }
  return "public companyos stdio profile";
}

function ompCommandError(error: unknown): string {
  const stderr = record(error).stderr;
  if (typeof stderr === "string") {
    const lines = stderr.split(/\r?\n/).map((line) => line.trim());
    const reason = lines.find((line) => line.startsWith("error:"));
    const permission = lines.find((line) => line.includes("EPERM:"));
    if (reason) return permission ? `${reason} (${permission})` : reason;
  }
  return detail(error).split("\n")[0];
}

async function inspectOmpVersion(): Promise<string> {
  try {
    const result = await execFileAsync("omp", ["--version"], { timeout: 10_000, maxBuffer: 64_000 });
    const version = result.stdout.trim();
    if (!version || version.length > 80 || version.includes("\n")) throw new Error("OMP did not return a concise version");
    return version;
  } catch (error) {
    throw new Error(`OMP version check failed: ${ompCommandError(error)}`);
  }
}

async function inspectOmpPluginDoctor(): Promise<void> {
  try {
    await execFileAsync("omp", ["plugin", "doctor"], { timeout: 30_000, maxBuffer: 128_000 });
  } catch (error) {
    throw new Error(`OMP plugin doctor failed: ${ompCommandError(error)}`);
  }
}

async function status(command: Extract<McpCliCommand, {kind: "status" | "doctor"}>, options: ExecutionOptions) {
  const checks: Check[] = [];
  const report: Record<string, unknown> = { schema: "hsm.company_os.mcp_cli_status.v1", ok: false, checks };
  if (command.kind === "doctor" && command.client === "omp") {
    try {
      checks.push({ id: "omp_version", ok: true, detail: await (options.ompVersion ?? inspectOmpVersion)() });
    } catch (error) {
      checks.push({ id: "omp_version", ok: false, detail: detail(error) });
    }
    try {
      await (options.ompPluginDoctor ?? inspectOmpPluginDoctor)();
      checks.push({ id: "omp_plugin_doctor", ok: true, detail: "OMP plugins passed their health check" });
    } catch (error) {
      checks.push({ id: "omp_plugin_doctor", ok: false, detail: detail(error) });
    }
    try {
      checks.push({ id: "omp_profile", ok: true, detail: await (options.ompProfile ?? inspectOmpProfile)() });
    } catch (error) {
      checks.push({ id: "omp_profile", ok: false, detail: detail(error) });
    }
  }
  let resolved: Awaited<ReturnType<typeof context>>;
  try {
    resolved = await context(command, options);
    report.company_id = resolved.companyId;
    report.host = resolved.client.apiBase;
    report.grant = { principal: resolved.principal, scopes: resolved.scopes };
    checks.push({ id: "cli_grant", ok: true, detail: "active company-bound CLI grant" });
  } catch (error) {
    checks.push({ id: "cli_grant", ok: false, detail: detail(error) });
    report.next_step = "Resolve the CLI session error, then run companyos mcp doctor.";
    return report;
  }
  try {
    const companyName = await verifyTerminalChatCompany(resolved.client, resolved.companyId);
    report.company_name = companyName;
    checks.push({ id: "company", ok: true, detail: companyName });
  } catch (error) {
    checks.push({ id: "company", ok: false, detail: detail(error) });
    report.next_step = "Reauthorize the selected company with companyos login --company ID.";
    return report;
  }
  try {
    const health = record(await resolved.client.get("/api/company/health"));
    if (health.probe_ok === false) throw new Error("host health probe reports unavailable");
    checks.push({ id: "host", ok: true, detail: "Company OS API responded" });
  } catch (error) {
    checks.push({ id: "host", ok: false, detail: detail(error) });
    report.next_step = "Start or reconnect the Company OS host, then retry companyos mcp doctor.";
    return report;
  }
  try {
    const connectors = await createCompanyOsToolHandlers(resolved.client).company_os_mcp_connectors({ company_id: resolved.companyId });
    const rows = connectorRows(connectors);
    report.connectors = { total: rows.length, enabled: rows.filter((row) => row.enabled === true).length };
    checks.push({ id: "connectors", ok: true, detail: `${rows.length} host-owned connector(s)` });
  } catch (error) {
    checks.push({ id: "connectors", ok: false, detail: detail(error) });
  }
  try {
    const tools = await (options.probe ?? inspectCliBoundMcp)(resolved.companyId);
    verifyCliReadOnlyTools(tools);
    report.mcp = { transport: "stdio", scope: "cli_read_only", tool_count: tools.length };
    checks.push({ id: "mcp_handshake", ok: true, detail: `${tools.length} CLI-bound tool(s) verified` });
  } catch (error) {
    checks.push({ id: "mcp_handshake", ok: false, detail: detail(error) });
  }
  report.ok = checks.every((check) => check.ok);
  if (!report.ok) report.next_step = checks.some((check) => check.id === "omp_profile" && !check.ok)
    ? "Run companyos mcp connect omp after the CLI and host checks pass."
    : "Fix the failed check shown above, then rerun companyos mcp doctor.";
  return report;
}

export async function executeMcpCommand(command: McpCliCommand, options: ExecutionOptions = {}): Promise<unknown> {
  if (command.kind === "help") return mcpHelpText(command.topic);
  if (command.kind === "serve" || command.kind === "connect") throw new Error("MCP transport and client connection require the public CLI entrypoint");
  if (command.kind === "status" || command.kind === "doctor") return status(command, options);
  const resolved = await context(command, options);
  if (command.kind === "tools") {
    const companyName = await verifyTerminalChatCompany(resolved.client, resolved.companyId);
    const all = await (options.probe ?? inspectCliBoundMcp)(resolved.companyId);
    verifyCliReadOnlyTools(all);
    const query = command.search?.toLowerCase();
    return {
      schema: "hsm.company_os.mcp_cli_tools.v1", company_id: resolved.companyId, company_name: companyName,
      scope: "cli_read_only", tools: query ? all.filter((tool) => `${tool.name} ${tool.description ?? ""}`.toLowerCase().includes(query)) : all,
    };
  }
  const tools = createCompanyOsToolHandlers(resolved.client);
  if (command.kind === "connector_lifecycle") {
    return tools.company_os_mcp_lifecycle({
      company_id: resolved.companyId, connector_id: command.connectorId, action: command.action,
      confirm: true, idempotency_key: command.idempotencyKey,
    });
  }
  if (command.kind !== "connector_read") throw new Error("unsupported MCP command");
  switch (command.action) {
    case "list": return tools.company_os_mcp_connectors({ company_id: resolved.companyId });
    case "show": return tools.company_os_mcp_connector({ company_id: resolved.companyId, connector_id: command.connectorId! });
    case "resources": return tools.company_os_mcp_resources({ company_id: resolved.companyId, connector_id: command.connectorId! });
    case "prompts": return tools.company_os_mcp_prompts({ company_id: resolved.companyId, connector_id: command.connectorId! });
  }
}

function cell(value: unknown, width = 48): string {
  const text = String(value ?? "").replace(/[\r\n\t]+/g, " ");
  return text.length > width ? `${text.slice(0, width - 1)}…` : text;
}

function table(columns: readonly string[], rows: string[][]): string {
  const widths = columns.map((column, index) => Math.max(column.length, ...rows.map((row) => row[index]?.length ?? 0)));
  return [columns, ...rows].map((row) => row.map((value, index) => value.padEnd(widths[index])).join("  ").trimEnd()).join("\n");
}

export function renderMcpResult(command: McpCliCommand, value: unknown): string {
  if (typeof value === "string") return value;
  if (command.kind === "help" || command.kind === "connect" || command.kind === "serve") return `${JSON.stringify(value, null, 2)}`;
  if (command.format === "json") return JSON.stringify(value, null, 2);
  const data = record(value);
  if (command.kind === "status" || command.kind === "doctor") {
    const checks = Array.isArray(data.checks) ? data.checks.map(record) : [];
    const lines = [`Company OS MCP: ${data.ok === true ? "ready" : "needs attention"}`];
    if (data.company_name) lines.push(`Company: ${cell(data.company_name)} (${cell(data.company_id)})`);
    if (data.host) lines.push(`Host: ${cell(data.host, 160)}`);
    if (command.kind === "status") {
      const mcp = record(data.mcp);
      const connectors = record(data.connectors);
      if (mcp.tool_count !== undefined) lines.push(`MCP: ${cell(mcp.tool_count)} read-only tools over stdio`);
      if (connectors.total !== undefined) lines.push(`Connectors: ${cell(connectors.total)} configured, ${cell(connectors.enabled)} enabled`);
      for (const check of checks.filter((entry) => entry.ok !== true)) {
        const label = String(check.id ?? "check").replaceAll("_", " ");
        lines.push(`${label === "cli grant" ? "CLI grant" : label}: ${cell(check.detail, 160)}`);
      }
    } else {
      lines.push("", table(["Check", "Result", "Detail"], checks.map((check) => [
        cell(check.id), check.ok === true ? "PASS" : "FAIL", cell(check.detail, 100),
      ])));
    }
    if (data.next_step) lines.push(`Next: ${cell(data.next_step, 160)}`);
    return lines.join("\n");
  }
  if (command.kind === "tools") {
    const tools = Array.isArray(data.tools) ? data.tools.map(record) : [];
    if (command.format === "quiet") return tools.map((tool) => String(tool.name ?? "")).filter(Boolean).join("\n");
    return tools.length ? table(["Tool", "Description"], tools.map((tool) => [cell(tool.name, 80), cell(tool.description, 90)])) : "No matching MCP tools.";
  }
  if (command.kind === "connector_read" && command.action === "list") {
    const connectors = connectorRows(value);
    if (command.format === "quiet") return connectors.map((row) => String(row.connector_id ?? "")).filter(Boolean).join("\n");
    return connectors.length ? table(["Connector", "Provider", "Status", "OAuth"], connectors.map((row) => [
      cell(row.connector_id), cell(row.provider), cell(row.status),
      cell(record(row.oauth).connected === true ? "connected" : record(row.oauth).status ?? "not connected"),
    ])) : "No MCP connectors configured for this company.";
  }
  if (command.kind === "connector_lifecycle") {
    const result = record(data.result);
    const lines = [`MCP connector ${command.connectorId}: ${cell(data.status ?? "unknown")} (${command.action})`];
    if (data.error_code) lines.push(`Reason: ${cell(data.error_code)}`);
    if (result.message) lines.push(`Detail: ${cell(result.message, 160)}`);
    if (data.receipt_id) lines.push(`Receipt: ${cell(data.receipt_id)}`);
    return lines.join("\n");
  }
  return JSON.stringify(value, null, 2);
}

export function mcpExitCode(command: McpCliCommand, value: unknown): number {
  // A failing check is the CLI-wide `check_failed` exit (10), not a crash.
  if ((command.kind === "status" || command.kind === "doctor") && record(value).ok !== true) return 10;
  if (command.kind === "connector_lifecycle" && record(value).accepted !== true) return 1;
  return 0;
}
