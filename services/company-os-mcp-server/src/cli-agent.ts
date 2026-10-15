import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";

import type { CompanyOsCliCommand } from "./cli-command.js";
import { EXIT_CODES } from "./cli-errors.js";
import { usageLine } from "./cli-parse.js";
import { COMMANDS } from "./cli-spec.js";
import { runSetup, type SetupAgentId, type SetupEnvironment, type SetupReport } from "./setup.js";

type AgentSetupCommand = Extract<CompanyOsCliCommand, { kind: "agent_setup" }>;

const SKILL_ROOTS = ["today", "doctor", "task", "run", "approval", "receipt", "verify", "memory", "usage", "cost", "api", "schema"];

/**
 * The agent-facing skill, generated from the command spec so it lists exactly
 * the commands this CLI accepts. Short on purpose: agents load it on demand
 * and ask `company-os schema CMD` for exact flags.
 */
export function skillMarkdown(): string {
  const commands = COMMANDS.filter((command) => !command.hidden && SKILL_ROOTS.includes(command.path[0]) && command.effect !== "launcher");
  const lines = [
    "---",
    "name: company-os",
    "description: Operate Company OS from the shell with the company-os CLI - read what needs attention, inspect tasks, runs, approvals, receipts, and memory, and make governed changes. Use when the user asks about their company's tasks, agent runs, approvals, receipts, spend, or memory.",
    "---",
    "",
    "# Company OS CLI",
    "",
    "`company-os` (also `cos`) talks to the user's Company OS host with their signed-in session.",
    "",
    "## Rules",
    "",
    "- Start with `company-os today` or a `list`/`show` read. Off a terminal every command prints the canonical JSON payload on stdout.",
    "- Save tokens with `--fields id,title,state` (bare `--fields` lists the names) and `--limit`. Use `--all` only when you need every page.",
    "- Before any change, run it with `--dry-run` and show the user the planned request. Add `--confirm` only when the user asked for that change. `--confirm` is not an approval.",
    "- Never decide an approval (`approval approve|reject|decide`) unless the user told you to decide that specific approval after reading `approval show`. The host refuses model-driven approval decisions anyway.",
    "- `task run` needs `--idempotency-key` naming the intent, e.g. `task:TASK_ID:run:1`; reuse it for an exact retry.",
    "- On failure, stderr is one JSON object with `kind`, `message`, `retryable`, and `hint`. Run the hint; retry only when `retryable` is true.",
    "- For exact flags, run `company-os schema <command>` (offline). For a route with no command, `company-os api GET /api/...`.",
    "",
    "## Exit codes",
    "",
    ...EXIT_CODES.map((entry) => `- ${entry.code} \`${entry.kind}\`: ${entry.meaning}`),
    "",
    "## Commands",
    "",
    ...commands.map((command) => `- \`${usageLine(command)}\` - ${command.summary}${command.hostCaveat ? ` Host: ${command.hostCaveat}` : ""}`),
    "",
  ];
  return lines.join("\n");
}

/** Where an agent loads user-level skills from, or undefined when it has no skills directory. */
export function skillPath(client: SetupAgentId, env: Pick<SetupEnvironment, "home" | "claudeConfigDir" | "codexHome">): string | undefined {
  if (client === "claude-code") return join(env.claudeConfigDir ?? join(env.home, ".claude"), "skills", "company-os", "SKILL.md");
  if (client === "codex") return join(env.codexHome ?? join(env.home, ".codex"), "skills", "company-os", "SKILL.md");
  return undefined;
}

export type SkillResult = {
  path?: string;
  action: "add" | "update" | "unchanged" | "unsupported" | "skipped";
  status: "written" | "unchanged" | "planned" | "unsupported" | "skipped" | "failed";
  error?: string;
  note?: string;
};

export type AgentSetupReport = {
  schema: "company_os.agent_setup.v1";
  ok: boolean;
  client: SetupAgentId;
  mode: "status" | "dry_run" | "applied";
  mcp: SetupReport;
  skill: SkillResult;
};

async function readOptional(path: string): Promise<string | undefined> {
  try {
    return await readFile(path, "utf8");
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
    throw error;
  }
}

async function installSkill(command: AgentSetupCommand, env: SetupEnvironment, preview: boolean): Promise<SkillResult> {
  if (!command.skill) return { action: "skipped", status: "skipped" };
  const path = skillPath(command.client, env);
  if (!path) {
    return {
      action: "unsupported",
      status: "unsupported",
      note: `${command.client} has no user skills directory; run \`company-os agent skill\` and add it to the agent's rules.`,
    };
  }
  try {
    const desired = skillMarkdown();
    const existing = await readOptional(path);
    const action = existing === undefined ? "add" : existing === desired ? "unchanged" : "update";
    if (action === "unchanged") return { path, action, status: "unchanged" };
    if (preview) return { path, action, status: "planned" };
    await mkdir(dirname(path), { recursive: true });
    const temporary = `${path}.${process.pid}.tmp`;
    await writeFile(temporary, desired, { mode: 0o644 });
    await rename(temporary, path);
    return { path, action, status: "written" };
  } catch (error) {
    return { path, action: "update", status: "failed", error: error instanceof Error ? error.message : String(error) };
  }
}

/** Register the MCP server for one agent and install the CLI skill where the agent has a skills directory. */
export async function runAgentSetup(command: AgentSetupCommand, env: SetupEnvironment, authHome?: string): Promise<AgentSetupReport> {
  const preview = command.dryRun || command.status;
  const mcp = await runSetup({ agents: [command.client], apiBase: command.apiBase, authHome, dryRun: preview, env });
  const skill = await installSkill(command, env, preview);
  return {
    schema: "company_os.agent_setup.v1",
    ok: mcp.ok && skill.status !== "failed",
    client: command.client,
    mode: command.status ? "status" : command.dryRun ? "dry_run" : "applied",
    mcp,
    skill,
  };
}
