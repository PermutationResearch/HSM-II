import { CompanyOsMcpApiError } from "./client.js";
import { bootstrapCompanion } from "./bootstrap.js";
import { connectCompanyOsHost, type CompanyOsHost } from "./integration.js";

type StringFlags = Record<string, string | undefined>;

export type CompanyOsCliCommand =
  | { kind: "help" }
  | {
      kind: "connect";
      host: CompanyOsHost;
      projectDir?: string;
      apiBase?: string;
      installDir?: string;
      installer?: string;
      start: boolean;
      openBrowser: boolean;
    };

const BOOLEAN_OPTIONS = new Set(["help", "no-start", "no-open", "open"]);

function usageError(message: string): Error {
  return new Error(`${message}\n\n${helpText()}`);
}

function parseFlags(
  tokens: string[],
  allowed: Set<string>,
): { positionals: string[]; values: StringFlags; booleans: Set<string> } {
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
      if (inline === undefined || inline === "true") booleans.add(name);
      else if (inline !== "false") throw usageError(`boolean option --${name} must be true or false`);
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

function optional(values: StringFlags, name: string): string | undefined {
  const value = values[name]?.trim();
  return value || undefined;
}

export function parseCliArgs(argv: string[]): CompanyOsCliCommand {
  if (argv.length === 0 || argv[0] === "help" || argv[0] === "--help") return { kind: "help" };
  const [rawCommand, ...rest] = argv;
  const command = rawCommand.replaceAll("_", "-").toLowerCase();
  if (command !== "connect") throw usageError(`unknown command ${rawCommand}`);
  const parsed = parseFlags(rest, new Set(["project-dir", "api-base", "install-dir", "installer"]));
  if (parsed.positionals.length !== 1) throw usageError("connect expects 1 positional argument");
  const host = parsed.positionals[0].toLowerCase();
  if (host !== "claude" && host !== "codex") throw usageError("connect host must be claude or codex");
  return {
    kind: "connect",
    host,
    projectDir: optional(parsed.values, "project-dir"),
    apiBase: optional(parsed.values, "api-base"),
    installDir: optional(parsed.values, "install-dir"),
    installer: optional(parsed.values, "installer"),
    start: !parsed.booleans.has("no-start"),
    openBrowser: parsed.booleans.has("open") && !parsed.booleans.has("no-open"),
  };
}

export async function executeCli(command: CompanyOsCliCommand): Promise<unknown> {
  if (command.kind === "help") return helpText();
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

export function helpText(): string {
  return `Company OS companion CLI

Usage:
  companyos connect codex|claude [--project-dir PATH] [--install-dir PATH] [--api-base URL] [--open]
  companyos connect codex|claude --no-start  # generate host config only`;
}

function errorPayload(error: unknown): Record<string, unknown> {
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
    const value = await executeCli(parseCliArgs(argv));
    stdout(`${typeof value === "string" ? value : JSON.stringify(value, null, 2)}\n`);
    return 0;
  } catch (error) {
    stderr(`${JSON.stringify(errorPayload(error), null, 2)}\n`);
    return 1;
  }
}
