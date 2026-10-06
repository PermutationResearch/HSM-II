import { execFile } from "node:child_process";
import { stat } from "node:fs/promises";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { isDeepStrictEqual, promisify } from "node:util";

import {
  compileCodexConfig,
  defaultManifest,
  mergeMcpServersJson,
  readRegularFile,
  serverEntry,
  writeAtomic,
  type CompanyOsIntegrationManifest,
  type McpServerEntry,
} from "./integration.js";

// `companyos setup` registers the Company OS MCP server with the coding agents
// installed for this user, the way `npx <server>@<version> setup` does for
// other MCP servers. It writes each agent's USER-level config (project-scoped
// config stays with `companyos connect`), never starts the stack, and never
// writes a credential: host credentials live in private binding files under
// HSMII_HOME, written by Passport commissioning.

export type SetupAgentId =
  | "claude-code"
  | "claude-desktop"
  | "codex"
  | "cursor"
  | "gemini"
  | "windsurf";

export const SETUP_AGENT_IDS: readonly SetupAgentId[] = [
  "claude-code",
  "claude-desktop",
  "codex",
  "cursor",
  "gemini",
  "windsurf",
];

export const DEFAULT_SETUP_API_BASE = "http://127.0.0.1:3847";

export type SetupEnvironment = {
  home: string;
  platform: NodeJS.Platform;
  /** Windows %APPDATA%, where Claude Desktop keeps its config. */
  appData?: string;
  claudeConfigDir?: string;
  codexHome?: string;
  /** Runs an installed CLI and resolves its stdout; rejects on a missing binary or nonzero exit. */
  exec: (file: string, args: string[]) => Promise<string>;
  fetchImpl: typeof fetch;
};

const execFileAsync = promisify(execFile);

export function defaultSetupEnvironment(): SetupEnvironment {
  return {
    home: homedir(),
    platform: process.platform,
    appData: process.env.APPDATA,
    claudeConfigDir: process.env.CLAUDE_CONFIG_DIR || undefined,
    codexHome: process.env.CODEX_HOME || undefined,
    exec: async (file, args) => (await execFileAsync(file, args, { timeout: 30_000 })).stdout,
    fetchImpl: fetch,
  };
}

type AgentSpec = {
  id: SetupAgentId;
  label: string;
  /** Any existing path means the agent is installed for this user. */
  detectPaths(env: SetupEnvironment): string[];
  configPath(env: SetupEnvironment): string;
  format: "mcp-servers-json" | "codex-toml";
  /** Claude Code reads a `type` field; the others take the bare stdio entry. */
  withType: boolean;
  /** Prefer the agent's own CLI, which owns a config file it rewrites while running. */
  cli?: "claude";
  restart: string;
};

function claudeDesktopDir(env: SetupEnvironment): string {
  if (env.platform === "darwin") return join(env.home, "Library", "Application Support", "Claude");
  if (env.platform === "win32") return join(env.appData ?? join(env.home, "AppData", "Roaming"), "Claude");
  return join(env.home, ".config", "Claude");
}

const AGENTS: readonly AgentSpec[] = [
  {
    id: "claude-code",
    label: "Claude Code",
    detectPaths: (env) => [
      join(env.claudeConfigDir ?? env.home, ".claude.json"),
      env.claudeConfigDir ?? join(env.home, ".claude"),
    ],
    configPath: (env) => join(env.claudeConfigDir ?? env.home, ".claude.json"),
    format: "mcp-servers-json",
    withType: true,
    cli: "claude",
    restart: "start a new Claude Code session",
  },
  {
    id: "claude-desktop",
    label: "Claude Desktop",
    detectPaths: (env) => [claudeDesktopDir(env)],
    configPath: (env) => join(claudeDesktopDir(env), "claude_desktop_config.json"),
    format: "mcp-servers-json",
    withType: false,
    restart: "quit and reopen Claude Desktop",
  },
  {
    id: "codex",
    label: "Codex",
    detectPaths: (env) => [env.codexHome ?? join(env.home, ".codex")],
    configPath: (env) => join(env.codexHome ?? join(env.home, ".codex"), "config.toml"),
    format: "codex-toml",
    withType: false,
    restart: "start a new Codex session",
  },
  {
    id: "cursor",
    label: "Cursor",
    detectPaths: (env) => [join(env.home, ".cursor")],
    configPath: (env) => join(env.home, ".cursor", "mcp.json"),
    format: "mcp-servers-json",
    withType: false,
    restart: "reload Cursor (Settings → MCP shows company-os)",
  },
  {
    id: "gemini",
    label: "Gemini CLI",
    detectPaths: (env) => [join(env.home, ".gemini")],
    configPath: (env) => join(env.home, ".gemini", "settings.json"),
    format: "mcp-servers-json",
    withType: false,
    restart: "restart Gemini CLI",
  },
  {
    id: "windsurf",
    label: "Windsurf",
    detectPaths: (env) => [join(env.home, ".codeium", "windsurf")],
    configPath: (env) => join(env.home, ".codeium", "windsurf", "mcp_config.json"),
    format: "mcp-servers-json",
    withType: false,
    restart: "reload Windsurf (Cascade → MCP servers shows company-os)",
  },
];

function agentSpec(id: SetupAgentId): AgentSpec {
  const spec = AGENTS.find((agent) => agent.id === id);
  if (!spec) throw new Error(`unknown setup agent ${id}`);
  return spec;
}

export function isSetupAgentId(value: string): value is SetupAgentId {
  return (SETUP_AGENT_IDS as readonly string[]).includes(value);
}

async function exists(path: string): Promise<boolean> {
  try {
    await stat(path);
    return true;
  } catch {
    return false;
  }
}

export type SetupDetection = { agent: SetupAgentId; label: string; path: string; detected: boolean };

export async function detectSetupAgents(env: SetupEnvironment): Promise<SetupDetection[]> {
  return Promise.all(
    AGENTS.map(async (spec) => ({
      agent: spec.id,
      label: spec.label,
      path: spec.configPath(env),
      detected: (await Promise.all(spec.detectPaths(env).map(exists))).some(Boolean),
    })),
  );
}

/**
 * Resolve an `--agents` value: a comma-separated list of agent ids, `detected`
 * (the default), or `all`. Unknown ids are refused by name.
 */
export function selectSetupAgents(raw: string | undefined, detections: SetupDetection[]): SetupAgentId[] {
  const value = (raw ?? "detected").trim().toLowerCase();
  if (value === "all") return [...SETUP_AGENT_IDS];
  if (value === "detected") return detections.filter((row) => row.detected).map((row) => row.agent);
  const ids = value.split(",").map((item) => item.trim()).filter(Boolean);
  const unknown = ids.filter((id) => !isSetupAgentId(id));
  if (ids.length === 0 || unknown.length > 0) {
    throw new Error(
      `--agents must be detected, all, or a comma-separated list of ${SETUP_AGENT_IDS.join(", ")}` +
        (unknown.length > 0 ? ` (unknown: ${unknown.join(", ")})` : ""),
    );
  }
  return [...new Set(ids)] as SetupAgentId[];
}

/** An http(s) origin plus optional path, without a trailing slash. */
export function normalizeSetupApiBase(raw: string): string {
  let url: URL;
  try {
    url = new URL(raw.trim());
  } catch {
    throw new Error(`Company OS API base must be an http(s) URL, got ${JSON.stringify(raw)}`);
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") {
    throw new Error(`Company OS API base must be an http(s) URL, got ${JSON.stringify(raw)}`);
  }
  if (url.username || url.password || url.search || url.hash) {
    throw new Error("Company OS API base must not carry credentials, a query, or a fragment");
  }
  return `${url.origin}${url.pathname.replace(/\/+$/, "")}`;
}

export type SetupAction = "add" | "update" | "unchanged";

export type SetupAgentResult = {
  agent: SetupAgentId;
  label: string;
  path: string;
  via: "file" | "claude-cli";
  action?: SetupAction;
  status: "written" | "unchanged" | "planned" | "failed";
  error?: string;
  restart: string;
};

type AgentPlan = {
  spec: AgentSpec;
  path: string;
  action: SetupAction;
  content: string;
  entry: McpServerEntry;
};

function currentJsonEntry(existing: string | undefined): unknown {
  if (!existing) return undefined;
  const parsed = JSON.parse(existing) as { mcpServers?: Record<string, unknown> } | null;
  return parsed?.mcpServers?.["company-os"];
}

async function planAgent(
  spec: AgentSpec,
  manifest: CompanyOsIntegrationManifest,
  env: SetupEnvironment,
): Promise<AgentPlan> {
  const path = spec.configPath(env);
  const entry = serverEntry(manifest, spec.withType);
  const existing = await readRegularFile(path);
  if (spec.format === "codex-toml") {
    const content = compileCodexConfig(existing ?? "", manifest);
    const action: SetupAction =
      existing === content ? "unchanged" : existing?.includes("[mcp_servers.company-os]") ? "update" : "add";
    return { spec, path, action, content, entry };
  }
  // mergeMcpServersJson throws on anything but a JSON object: that agent is
  // reported failed and its file is left exactly as it was.
  const content = mergeMcpServersJson(existing, entry, path);
  const current = currentJsonEntry(existing);
  const action: SetupAction =
    current === undefined ? "add" : isDeepStrictEqual(current, entry) ? "unchanged" : "update";
  return { spec, path, action, content, entry };
}

async function claudeCliAvailable(env: SetupEnvironment): Promise<boolean> {
  try {
    await env.exec("claude", ["--version"]);
    return true;
  } catch {
    return false;
  }
}

async function applyPlan(plan: AgentPlan, env: SetupEnvironment, viaClaudeCli: boolean): Promise<void> {
  if (plan.action === "unchanged") return;
  if (viaClaudeCli) {
    // `add-json` refuses a name that already exists, so replace in two steps.
    if (plan.action === "update") await env.exec("claude", ["mcp", "remove", "-s", "user", "company-os"]);
    await env.exec("claude", ["mcp", "add-json", "-s", "user", "company-os", JSON.stringify(plan.entry)]);
    return;
  }
  await writeAtomic(plan.path, plan.content);
}

export type SetupApiProbe = { base: string; reachable: boolean; status?: number; error?: string };

async function probeApi(apiBase: string, env: SetupEnvironment): Promise<SetupApiProbe> {
  try {
    const response = await env.fetchImpl(`${apiBase}/api/company/health`, {
      signal: AbortSignal.timeout(2_000),
    });
    return { base: apiBase, reachable: response.ok, status: response.status };
  } catch (error) {
    return { base: apiBase, reachable: false, error: error instanceof Error ? error.message : String(error) };
  }
}

export type SetupReport = {
  schema: "hsm.company_os.setup.v1";
  ok: boolean;
  dry_run: boolean;
  server: McpServerEntry;
  api: SetupApiProbe;
  agents: SetupAgentResult[];
  next_step: string;
};

export type SetupOptions = {
  agents: SetupAgentId[];
  apiBase?: string;
  authHome?: string;
  dryRun: boolean;
  env?: SetupEnvironment;
};

export async function runSetup(options: SetupOptions): Promise<SetupReport> {
  const env = options.env ?? defaultSetupEnvironment();
  const apiBase = normalizeSetupApiBase(options.apiBase ?? DEFAULT_SETUP_API_BASE);
  const manifest = defaultManifest(apiBase, options.authHome ? resolve(options.authHome) : undefined);
  const useClaudeCli = options.agents.includes("claude-code") && (await claudeCliAvailable(env));
  const results: SetupAgentResult[] = [];
  // One agent's unreadable config never stops the others.
  for (const id of options.agents) {
    const spec = agentSpec(id);
    const via = spec.cli === "claude" && useClaudeCli ? "claude-cli" : "file";
    const base = { agent: id, label: spec.label, path: spec.configPath(env), via, restart: spec.restart } as const;
    try {
      const plan = await planAgent(spec, manifest, env);
      if (!options.dryRun) await applyPlan(plan, env, via === "claude-cli");
      results.push({
        ...base,
        action: plan.action,
        status: plan.action === "unchanged" ? "unchanged" : options.dryRun ? "planned" : "written",
      });
    } catch (error) {
      results.push({
        ...base,
        status: "failed",
        error: `${error instanceof Error ? error.message : String(error)}; left untouched`,
      });
    }
  }
  const written = results.filter((row) => row.status === "written");
  const nextStep =
    results.length === 0
      ? "No supported agent was selected or detected; pass --agents with one of " + SETUP_AGENT_IDS.join(", ")
      : options.dryRun
        ? "Dry run: nothing was written. Re-run without --dry-run to apply."
        : written.length === 0
          ? "Every selected agent is already configured."
          : `Restart to load company-os: ${written.map((row) => row.restart).join("; ")}. Then ask the agent to start the Company Passport.`;
  return {
    schema: "hsm.company_os.setup.v1",
    ok: results.every((row) => row.status !== "failed"),
    dry_run: options.dryRun,
    server: serverEntry(manifest, false),
    api: await probeApi(apiBase, env),
    agents: results,
    next_step: nextStep,
  };
}

export type SetupPromptIo = {
  /** Asks one question and resolves the answer line (without its newline). */
  ask: (question: string) => Promise<string>;
  /** Writes guidance text; prompts never go to stdout, which carries the JSON report. */
  write: (text: string) => void;
};

/**
 * The guided flow: pick agents (detected ones preselected), confirm the API
 * base, review the exact files, then apply. Declining writes nothing.
 */
export async function runInteractiveSetup(
  io: SetupPromptIo,
  options: { apiBase?: string; authHome?: string; env?: SetupEnvironment },
): Promise<SetupReport | { schema: "hsm.company_os.setup.v1"; ok: true; cancelled: true }> {
  const env = options.env ?? defaultSetupEnvironment();
  const detections = await detectSetupAgents(env);
  io.write("Company OS setup: register the Company OS MCP server with your coding agents.\n\n");
  detections.forEach((row, index) => {
    io.write(`  ${index + 1}. [${row.detected ? "x" : " "}] ${row.label.padEnd(15)} ${row.path}${row.detected ? "  (detected)" : ""}\n`);
  });
  const preselected = detections.flatMap((row, index) => (row.detected ? [String(index + 1)] : []));
  const picked = (await io.ask(`\nAgents to configure, numbers or ids [${preselected.join(",") || "none"}]: `)).trim();
  const tokens = (picked || preselected.join(",")).split(",").map((item) => item.trim()).filter(Boolean);
  const agents = tokens.map((token) => {
    const byNumber = /^\d+$/.test(token) ? detections[Number(token) - 1]?.agent : undefined;
    const id = byNumber ?? token.toLowerCase();
    if (!isSetupAgentId(id)) throw new Error(`unknown agent ${JSON.stringify(token)}`);
    return id;
  });
  if (agents.length === 0) {
    io.write("No agents selected; nothing changed.\n");
    return { schema: "hsm.company_os.setup.v1", ok: true, cancelled: true };
  }
  const defaultBase = options.apiBase ?? DEFAULT_SETUP_API_BASE;
  const apiBase = normalizeSetupApiBase((await io.ask(`Company OS API base [${defaultBase}]: `)).trim() || defaultBase);
  const selected = [...new Set(agents)];
  const plan = await runSetup({ agents: selected, apiBase, authHome: options.authHome, dryRun: true, env });
  io.write("\nPlanned changes:\n");
  for (const row of plan.agents) {
    io.write(`  ${row.label.padEnd(15)} ${row.status === "failed" ? `cannot configure: ${row.error}` : `${row.action} ${row.path}`}\n`);
  }
  if (!plan.api.reachable) {
    io.write(`\nNote: ${apiBase} is not answering yet. The entry still works once Company OS is running (companyos connect starts it).\n`);
  }
  const confirm = (await io.ask(`\nApply to ${selected.length} agent(s)? [Y/n]: `)).trim().toLowerCase();
  if (confirm && confirm !== "y" && confirm !== "yes") {
    io.write("Cancelled; nothing changed.\n");
    return { schema: "hsm.company_os.setup.v1", ok: true, cancelled: true };
  }
  return runSetup({ agents: selected, apiBase, authHome: options.authHome, dryRun: false, env });
}
