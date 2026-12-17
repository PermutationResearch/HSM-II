import { createRequire } from "node:module";

import type { CompanyOsCliCommand } from "./cli-command.js";
import { CliUsageError, EXIT_CODES } from "./cli-errors.js";
import { GLOBAL_FLAGS } from "./cli-output.js";
import { COMMAND_GROUPS, COMMANDS, orList, type CommandSpec, type FlagSpec, type ParsedInput } from "./cli-spec.js";

export const CLI_SCHEMA_ID = "company_os.cli.schema.v1";

export function cliVersion(): string {
  try {
    const version = (createRequire(import.meta.url)("../package.json") as { version?: unknown }).version;
    return typeof version === "string" ? version : "unknown";
  } catch {
    return "unknown";
  }
}

// ---------------------------------------------------------------------------
// Command tree

type Node = { word: string; children: Map<string, Node>; command?: CommandSpec; alias?: boolean };

/** `task_list`, `Task List`, and `task list` name the same words; a leading `__` marks internal commands. */
function normalizeWord(word: string): string {
  const internal = /^_+/.exec(word)?.[0] ?? "";
  return internal + word.slice(internal.length).replaceAll("_", "-").toLowerCase();
}

function buildTree(): Node {
  const root: Node = { word: "", children: new Map() };
  const insert = (path: readonly string[], command: CommandSpec, alias: boolean) => {
    let node = root;
    for (const word of path) {
      let child = node.children.get(normalizeWord(word));
      if (!child) {
        child = { word, children: new Map() };
        node.children.set(normalizeWord(word), child);
      }
      node = child;
    }
    if (node.command && node.command !== command) {
      throw new Error(`CLI spec defines ${path.join(" ")} twice (${node.command.id}, ${command.id})`);
    }
    node.command = command;
    node.alias = alias;
  };
  for (const command of COMMANDS) {
    insert(command.path, command, false);
    for (const alias of command.aliases ?? []) insert(alias, command, true);
  }
  return root;
}

const TREE = buildTree();

/** Words of a group node's canonical (non-alias, non-hidden) children, for "X expects a, b, or c". */
function childWords(node: Node): string[] {
  return [...node.children.values()]
    .filter((child) => (child.command && !child.alias && !child.command.hidden) || (!child.command && child.children.size > 0))
    .map((child) => child.word);
}

type Resolution = { node: Node; depth: number; words: string[] };

function resolvePath(tokens: readonly string[]): Resolution {
  let node = TREE;
  let depth = 0;
  const words: string[] = [];
  while (depth < tokens.length) {
    const token = tokens[depth];
    if (token.startsWith("-")) break;
    const child = node.children.get(normalizeWord(token));
    if (!child) break;
    node = child;
    words.push(child.word);
    depth += 1;
  }
  return { node, depth, words };
}

/** The spec for a command path (canonical or alias), if it names one. */
export function findCommand(words: readonly string[]): CommandSpec | undefined {
  const { node, depth } = resolvePath(words);
  return depth === words.length ? node.command : undefined;
}

/** The command an argv names, ignoring its arguments; undefined for unknown or partial paths. */
export function commandForArgv(argv: readonly string[]): CommandSpec | undefined {
  return resolvePath(argv).node.command;
}

// ---------------------------------------------------------------------------
// Flags

const KNOWN_FLAGS = new Set<string>();
for (const command of COMMANDS) {
  for (const flag of command.flags ?? []) {
    KNOWN_FLAGS.add(flag.name);
    for (const alias of flag.aliases ?? []) KNOWN_FLAGS.add(alias);
  }
}

const CONTROL = /[\u0000-\u001f\u007f]/;

function convert(flag: FlagSpec, raw: string, label: string): string | number | undefined {
  if (flag.type === "integer") {
    const value = raw.trim();
    if (!/^\d+$/.test(value)) throw new CliUsageError(`option --${flag.name} must be an integer`, label);
    const parsed = Number(value);
    const min = flag.min ?? 0;
    const max = flag.max ?? Number.MAX_SAFE_INTEGER;
    if (!Number.isSafeInteger(parsed) || parsed < min || parsed > max) {
      throw new CliUsageError(`option --${flag.name} must be between ${min} and ${max}`, label);
    }
    return parsed;
  }
  if (flag.type === "enum") {
    const value = raw.trim().toLowerCase();
    if (!(flag.values ?? []).includes(value)) throw new CliUsageError(`--${flag.name} must be ${orList(flag.values ?? [])}`, label);
    return value;
  }
  const value = raw.trim();
  return value || undefined;
}

function parseTokens(command: CommandSpec, tokens: readonly string[], invokedAs: readonly string[], env: Record<string, string | undefined>): ParsedInput {
  const label = invokedAs.join(" ");
  const canonical = command.path.join(" ");
  const byName = new Map<string, FlagSpec>();
  const byShort = new Map<string, FlagSpec>();
  for (const flag of command.flags ?? []) {
    byName.set(flag.name, flag);
    for (const alias of flag.aliases ?? []) byName.set(alias, flag);
    if (flag.short) byShort.set(flag.short, flag);
  }
  const values: ParsedInput["values"] = {};
  const positionals: string[] = [];
  let boundary = false;
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (boundary || token === "-" || !token.startsWith("-")) {
      positionals.push(token);
      continue;
    }
    if (token === "--") {
      boundary = true;
      continue;
    }
    let flag: FlagSpec | undefined;
    let inline: string | undefined;
    let shown: string;
    if (token.startsWith("--")) {
      const raw = token.slice(2);
      const equals = raw.indexOf("=");
      const name = equals === -1 ? raw : raw.slice(0, equals);
      inline = equals === -1 ? undefined : raw.slice(equals + 1);
      shown = `--${name}`;
      flag = byName.get(name);
      if (!flag) {
        throw new CliUsageError(
          name && KNOWN_FLAGS.has(name) ? `${label} does not accept --${name}` : `unknown option --${name}`,
          canonical,
        );
      }
    } else {
      shown = token.slice(0, 2);
      flag = byShort.get(token.slice(1, 2));
      if (!flag) throw new CliUsageError(`unknown option ${token}`, canonical);
      if (token.length > 2) inline = token.slice(2);
    }
    if (flag.type === "boolean") {
      if (inline === undefined || inline === "true") values[flag.name] = true;
      else if (inline === "false") values[flag.name] = false;
      else throw new CliUsageError(`boolean option ${shown} must be true or false`, canonical);
      continue;
    }
    const raw = inline ?? tokens[++index];
    if (raw === undefined || raw.startsWith("--")) throw new CliUsageError(`option --${flag.name} requires a value`, canonical);
    if (flag.type === "map") {
      const equals = raw.indexOf("=");
      const key = equals <= 0 ? "" : raw.slice(0, equals).trim();
      if (!key || CONTROL.test(key) || key.length > 256) throw new CliUsageError(`--${flag.name} expects KEY=VALUE`, canonical);
      const map = (values[flag.name] as Record<string, string> | undefined) ?? {};
      map[key] = raw.slice(equals + 1);
      values[flag.name] = map;
      continue;
    }
    values[flag.name] = convert(flag, raw, canonical);
  }

  const specArgs = command.args ?? [];
  const requiredCount = specArgs.filter((spec) => !spec.optional).length;
  if (positionals.length < requiredCount || positionals.length > specArgs.length) {
    const plural = (count: number) => `${count} positional argument${count === 1 ? "" : "s"}`;
    throw new CliUsageError(
      requiredCount === specArgs.length
        ? `${label} expects ${plural(specArgs.length)}`
        : positionals.length > specArgs.length
          ? `${label} expects at most ${plural(specArgs.length)}`
          : `${label} expects at least ${plural(requiredCount)}`,
      canonical,
    );
  }
  const args: Record<string, string | undefined> = {};
  specArgs.forEach((spec, position) => {
    args[spec.name] = positionals[position];
  });

  for (const flag of command.flags ?? []) {
    if (values[flag.name] === undefined && flag.env) {
      const fromEnv = env[flag.env]?.trim();
      if (fromEnv) values[flag.name] = convert(flag, fromEnv, canonical);
    }
    if (flag.required && values[flag.name] === undefined) {
      throw new CliUsageError(`option --${flag.name} is required`, canonical);
    }
  }
  return { path: command.path, invokedAs, args, positionals, tokens: [...tokens], values };
}

const HELP_TOKENS = new Set(["--help", "-h", "--help=true"]);

/**
 * Parse operator CLI argv (global output flags already removed) into one
 * command. Every error is a `CliUsageError` naming the command it belongs to.
 */
export function parseCommandLine(argv: readonly string[], env: Record<string, string | undefined> = process.env): CompanyOsCliCommand {
  if (argv.length === 0 || argv[0] === "--help" || argv[0] === "-h") return { kind: "help" };
  const { node, depth, words } = resolvePath(argv);
  if (depth === 0) {
    const first = argv[0];
    throw new CliUsageError(first.startsWith("-") ? `unknown option ${first}` : `unknown command ${first}`);
  }
  const rest = argv.slice(depth);
  const boundary = rest.indexOf("--");
  const beforeBoundary = boundary === -1 ? rest : rest.slice(0, boundary);
  const command = node.command;
  if (!command) {
    if (beforeBoundary.some((token) => HELP_TOKENS.has(token))) return { kind: "help", topic: words };
    throw new CliUsageError(`${words.join(" ")} expects ${orList(childWords(node))}`, words.join(" "));
  }
  if (command.id !== "mcp" && command.id !== "help" && beforeBoundary.some((token) => HELP_TOKENS.has(token))) {
    return { kind: "help", topic: [...command.path] };
  }
  if (command.passthrough) {
    return command.build({ path: command.path, invokedAs: words, args: {}, positionals: [], tokens: rest, values: {} });
  }
  return command.build(parseTokens(command, rest, words, env));
}

// ---------------------------------------------------------------------------
// Help

const BIN = "company-os";

function flagUsage(flag: FlagSpec): string {
  if (flag.type === "boolean") return `--${flag.name}`;
  const value = flag.type === "enum" ? (flag.values ?? []).join("|") : flag.valueName ?? "VALUE";
  return `--${flag.name} ${value}`;
}

export function usageLine(command: CommandSpec): string {
  if (command.usageLines?.length && command.passthrough) return command.usageLines[0];
  const parts = [BIN, ...command.path];
  for (const spec of command.args ?? []) parts.push(spec.optional ? `[${spec.name.toUpperCase()}]` : spec.name.toUpperCase());
  for (const flag of command.flags ?? []) {
    if (flag.required) parts.push(flagUsage(flag));
  }
  const optionalFlags = (command.flags ?? []).filter((flag) => !flag.required);
  if (optionalFlags.length) parts.push("[flags]");
  return parts.join(" ");
}

function effectLine(command: CommandSpec): string {
  switch (command.effect) {
    case "read":
      return "read — one host read; safe to repeat.";
    case "stream":
      return "stream — NDJSON on stdout until the subject ends.";
    case "session":
      return "session — changes this machine's sign-in or agent configuration.";
    case "local":
      return "local — no network, no side effects.";
    case "launcher":
      return "launcher — handed to the local stack launcher (source checkout or COMPANY_OS_LAUNCHER).";
    case "write": {
      const mutation = command.mutation;
      if (!mutation) return "write — the host decides; no --confirm or --dry-run.";
      const parts = ["write — governed host mutation"];
      if (mutation.confirm) parts.push("needs --confirm (a terminal asks instead)");
      if (mutation.dryRun) parts.push("--dry-run previews the request");
      if (mutation.idempotency === "required") parts.push("--idempotency-key required");
      return `${parts.join("; ")}.`;
    }
  }
}

function columns(rows: Array<[string, string]>, indent = "  "): string[] {
  const width = Math.min(40, Math.max(0, ...rows.map(([left]) => left.length)));
  return rows.map(([left, right]) => (left.length > width ? `${indent}${left}\n${indent}${" ".repeat(width)}  ${right}` : `${indent}${left.padEnd(width)}  ${right}`));
}

function commandHelp(command: CommandSpec): string {
  const lines = [`${BIN} ${command.path.join(" ")} — ${command.summary}`, "", "Usage:"];
  for (const line of command.usageLines?.length ? command.usageLines : [usageLine(command)]) lines.push(`  ${line}`);
  if (command.description) lines.push("", command.description);
  if (command.hostCaveat) lines.push("", `Host: ${command.hostCaveat}`);
  const aliases = (command.aliases ?? []).map((alias) => `${BIN} ${alias.join(" ")}`);
  if (aliases.length) lines.push("", `Aliases: ${aliases.join(", ")}`);
  if (command.args?.length) {
    lines.push("", "Arguments:", ...columns(command.args.map((spec) => [spec.optional ? `[${spec.name.toUpperCase()}]` : spec.name.toUpperCase(), spec.description])));
  }
  if (command.flags?.length) {
    lines.push(
      "",
      "Flags:",
      ...columns(command.flags.map((flag) => {
        const extra = [
          ...(flag.short ? [`-${flag.short}`] : []),
          ...(flag.aliases ?? []).map((alias) => `--${alias}`),
        ];
        const notes = [flag.required ? "required" : "", flag.env ? `env ${flag.env}` : ""].filter(Boolean);
        return [
          `${flagUsage(flag)}${extra.length ? ` (${extra.join(", ")})` : ""}`,
          `${flag.description}${notes.length ? ` [${notes.join("; ")}]` : ""}`,
        ];
      })),
    );
  }
  lines.push("", `Effect: ${effectLine(command)}`);
  if (command.examples?.length) lines.push("", "Examples:", ...command.examples.map((example) => `  ${example}`));
  lines.push("", "Global flags: --json, --format json|table|ids, --fields a,b, --all, --no-input, --no-color. Run `company-os help` for all commands.");
  return lines.join("\n");
}

function groupHelp(words: readonly string[], node: Node): string {
  const lines = [`${BIN} ${words.join(" ")}`, "", "Commands:"];
  const rows: Array<[string, string]> = [];
  const visit = (current: Node) => {
    for (const child of current.children.values()) {
      if (child.command && !child.alias && !child.command.hidden) rows.push([child.command.path.join(" "), child.command.summary]);
      else if (!child.command) visit(child);
    }
  };
  visit(node);
  lines.push(...columns(rows), "", `Run \`${BIN} ${words.join(" ")} <command> --help\` for details.`);
  return lines.join("\n");
}

/**
 * Coding agents announce themselves through their environment. The list
 * matches what Stripe's CLI checks; a bare `AGENT` is too generic to trust.
 */
const AGENT_ENV_MARKERS = ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CODEX_SANDBOX", "CURSOR_AGENT", "GEMINI_CLI", "CLINE_ACTIVE", "OPENCODE", "AI_AGENT"];

export function detectCodingAgent(env: Record<string, string | undefined> = process.env): string | undefined {
  return AGENT_ENV_MARKERS.find((name) => (env[name] ?? "").trim() !== "");
}

const AGENT_GUIDANCE = [
  "[Agent guidance]",
  `  Start with \`${BIN} doctor --json\`, then \`${BIN} today --json\` for the work that needs a person or an agent now.`,
  `  Discover commands with \`${BIN} --map\` (or \`--map=json\`), then \`${BIN} <command> --help\` or \`${BIN} schema <command>\`.`,
  "  Off a terminal every command prints its canonical JSON payload; errors are one JSON line on stderr.",
  "  Preview every mutation with --dry-run, then rerun with --confirm. --confirm is not an approval.",
  "  Exit 5 (approval_pending) means a person must decide; do not retry. Exit 9 is safe to retry; exit 1 is not.",
  `  Never sign in for the user. Run \`${BIN} login --device\` and give them the printed link; it already holds the code.`,
];

export function rootHelp(env: Record<string, string | undefined> = process.env): string {
  const lines = [
    "Company OS command line — one CLI for operators and coding agents.",
    "",
    `Usage: ${BIN} <command> [arguments] [flags]     (also installed as \`cos\`)`,
  ];
  const listed = new Set<string>();
  for (const group of COMMAND_GROUPS) {
    const rows: Array<[string, string]> = [];
    for (const root of group.roots) {
      for (const command of COMMANDS) {
        if (command.hidden || command.path[0] !== root || listed.has(command.id)) continue;
        listed.add(command.id);
        rows.push([command.path.join(" "), command.summary]);
      }
    }
    if (rows.length) lines.push("", `${group.title}:`, ...columns(rows));
  }
  lines.push(
    "",
    "Output: a table on a terminal, the canonical JSON payload everywhere else. --json, --format json|table|ids,",
    "--fields a,b (bare --fields lists them), --all (every page), --quiet (ids only), --no-input, --no-color.",
    "",
    "Safety: mutations need --confirm (on a terminal you are asked instead) and accept --dry-run.",
    "--confirm acknowledges your request; it is not an approval. The host still applies its own checks.",
    "",
    `Exit codes: ${EXIT_CODES.map((entry) => `${entry.code} ${entry.kind}`).join(", ")}.`,
    "Errors are one JSON object on stderr with kind, message, exit_code, retryable, and a hint.",
    "",
    `Run \`${BIN} <command> --help\` for a command, \`${BIN} --map\` for the whole tree, \`${BIN} schema\` for all of it as JSON.`,
  );
  if (detectCodingAgent(env)) lines.push("", ...AGENT_GUIDANCE);
  return lines.join("\n");
}

export type CommandMapFormat = "tree" | "paths" | "json";

/**
 * Every visible command in one call, so a person or an agent can see the
 * whole surface before drilling into `--help`. Hidden commands are omitted.
 */
export function commandMap(format: CommandMapFormat = "tree"): string {
  const visible = COMMANDS.filter((command) => !command.hidden);
  if (format === "json") {
    return JSON.stringify(visible.map((command) => ({
      path: command.path.join(" "),
      summary: command.summary,
      effect: command.effect,
      ...(command.aliases?.length ? { aliases: command.aliases.map((alias) => alias.join(" ")) } : {}),
    })), null, 2);
  }
  if (format === "paths") return columns(visible.map((command) => [command.path.join(" "), command.summary])).join("\n");
  const lines: string[] = [BIN];
  const roots = [...new Set(visible.map((command) => command.path[0]))];
  for (const root of roots) {
    const children = visible.filter((command) => command.path[0] === root);
    const single = children.length === 1 && children[0].path.length === 1;
    lines.push(`  ${root}${single ? `  — ${children[0].summary}` : ""}`);
    if (single) continue;
    for (const command of children) {
      lines.push(`    ${command.path.slice(1).join(" ") || "(itself)"}  — ${command.summary}`);
    }
  }
  return lines.join("\n");
}

export function parseMapFlag(token: string | undefined): CommandMapFormat | undefined {
  if (token === "--map") return "tree";
  const match = /^--map=(.+)$/.exec(token ?? "");
  if (!match) return undefined;
  const format = match[1];
  if (format === "tree" || format === "paths" || format === "json") return format;
  throw new CliUsageError(`--map expects tree, paths, or json`);
}

/** Help for a topic path: a command, a group of commands, or the root. */
export function helpFor(topic?: readonly string[]): string {
  if (!topic?.length) return rootHelp();
  const { node, depth, words } = resolvePath(topic);
  if (depth !== topic.length || depth === 0) {
    throw new CliUsageError(`no help topic ${topic.join(" ")}`);
  }
  return node.command ? commandHelp(node.command) : groupHelp(words, node);
}

// ---------------------------------------------------------------------------
// Schema

function flagSchema(flag: FlagSpec): Record<string, unknown> {
  return {
    name: flag.name,
    type: flag.type,
    ...(flag.aliases?.length ? { aliases: flag.aliases } : {}),
    ...(flag.short ? { short: flag.short } : {}),
    ...(flag.valueName ? { value_name: flag.valueName } : {}),
    required: flag.required === true,
    ...(flag.min !== undefined ? { min: flag.min } : {}),
    ...(flag.max !== undefined ? { max: flag.max } : {}),
    ...(flag.values ? { values: flag.values } : {}),
    ...(flag.env ? { env: flag.env } : {}),
    ...(flag.type === "map" ? { repeatable: true } : {}),
    description: flag.description,
  };
}

export function commandSchema(command: CommandSpec): Record<string, unknown> {
  return {
    id: command.id,
    path: command.path,
    aliases: command.aliases ?? [],
    summary: command.summary,
    ...(command.description ? { description: command.description } : {}),
    ...(command.hostCaveat ? { host_caveat: command.hostCaveat } : {}),
    usage: command.usageLines?.length ? command.usageLines : [usageLine(command)],
    args: (command.args ?? []).map((spec) => ({ name: spec.name, required: !spec.optional, description: spec.description })),
    flags: (command.flags ?? []).map(flagSchema),
    effect: command.effect,
    ...(command.mutation ? { mutation: command.mutation } : {}),
    output: command.output,
    ...(command.paging ? { paging: command.paging } : {}),
    ...(command.tool ? { tool: command.tool } : {}),
    ...(command.passthrough ? { passthrough: true } : {}),
    examples: command.examples ?? [],
  };
}

/** The offline, versioned description of the whole CLI (or one command or group). */
export function cliSchema(topic?: readonly string[]): Record<string, unknown> {
  let commands = COMMANDS.filter((command) => !command.hidden);
  if (topic?.length) {
    const { depth, words } = resolvePath(topic);
    if (depth !== topic.length) throw new CliUsageError(`no command ${topic.join(" ")}`, "schema");
    const target = findCommand(words);
    commands = target
      ? [target]
      : commands.filter((command) => words.every((word, index) => command.path[index] === word));
  }
  return {
    schema: CLI_SCHEMA_ID,
    version: cliVersion(),
    binaries: ["company-os", "cos", "companyos"],
    conventions: {
      stdout: "Data only: the canonical JSON payload off a terminal, a table on one. Streams are NDJSON.",
      stderr: "Diagnostics. Errors are one JSON object with error, kind, message, exit_code, retryable, and hint.",
      confirm: "--confirm acknowledges a requested mutation. It is not an approval and grants no authority.",
      prompts: "The CLI prompts only when stdin and stderr are terminals and --no-input is absent.",
    },
    global_flags: GLOBAL_FLAGS,
    exit_codes: EXIT_CODES,
    commands: commands.map(commandSchema),
  };
}
