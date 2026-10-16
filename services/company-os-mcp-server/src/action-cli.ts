import { execFile } from "node:child_process";
import { access } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { createCompanyOsToolHandlers } from "./client.js";
import { defaultCliAuth, resolveCliClient } from "./cli-client.js";
import { COMPANY_OS_ACTIONS, invokeCompanyOsAction, type CompanyOsActionInput, type RegisteredCommandInput } from "./action-system.js";

const execute = promisify(execFile);
type ActionProcess = (file: string, args: string[], options: {
  maxBuffer: number; timeout: number; env?: NodeJS.ProcessEnv;
}) => Promise<{ stdout: string }>;
const launcher = fileURLToPath(new URL("../../../scripts/company-os", import.meta.url));
const readiness = fileURLToPath(new URL("../../../scripts/company-os-readiness.mjs", import.meta.url));

export function parseActionCli(argv: string[]): { list: true } | { input: CompanyOsActionInput } {
  const boundary = argv.indexOf("--");
  const tokens = argv.filter((arg, index) => arg !== "--json" || (boundary >= 0 && index > boundary));
  if (tokens.length === 1 && tokens[0] === "list") return { list: true };
  if (tokens[0] !== "invoke") throw new Error("Usage: company-os action list | action invoke <id> [--json]");
  const action = tokens[1];
  if (action === "cockpit.refresh" || action === "workspace.start") {
    if (tokens.length !== 2) throw new Error(`${action} accepts no arguments`);
    return { input: { action } };
  }
  if (action !== "command.dispatch") throw new Error(`Unknown Company OS action: ${action ?? ""}`);
  const command: RegisteredCommandInput = { operation: "", args: [] };
  const names = new Set(["operation", "company-id", "idempotency-key", "approval-id", "task-id", "run-id"]);
  for (let index = 2; index < tokens.length; index++) {
    const token = tokens[index];
    if (token === "--") { command.args = tokens.slice(index + 1); break; }
    if (token === "--confirm") { command.confirm = true; continue; }
    const name = token?.slice(2);
    if (!token?.startsWith("--") || !names.has(name)) throw new Error(`Unknown action flag: ${token}`);
    const value = tokens[++index];
    if (!value || value.startsWith("--")) throw new Error(`Missing value for ${token}`);
    Object.assign(command, { [name.replaceAll("-", "_")]: value });
  }
  if (!command.operation.trim()) throw new Error("command.dispatch requires --operation");
  return { input: { action, command } };
}

export async function executeActionCli(argv: string[], executeProcess: ActionProcess = execute): Promise<unknown> {
  const parsed = parseActionCli(argv);
  if ("list" in parsed) return { schema: "hsm.company_os.action_catalog.v1", actions: COMPANY_OS_ACTIONS };
  return invokeCompanyOsAction(parsed.input, {
    refreshCockpit: async () => {
      await access(readiness);
      const result = await executeProcess(process.execPath, [readiness, "--json"], { maxBuffer: 2 * 1024 * 1024, timeout: 120_000 });
      return JSON.parse(result.stdout);
    },
    startWorkspace: async () => {
      // Fixed source-checkout entrypoint; never execute a model supplied path or flags.
      await access(launcher);
      await executeProcess("bash", [launcher, "up", "--no-open"], {
        maxBuffer: 2 * 1024 * 1024, timeout: 300_000,
        env: { ...process.env, HSM_AGENTCHAT_STAY_RESIDENT: "0" },
      });
      const result = await executeProcess("bash", [launcher, "status"], { maxBuffer: 2 * 1024 * 1024, timeout: 30_000 });
      const workspaceUrl = result.stdout.trim().replace(/^company-os:\s*/, "");
      const url = new URL(workspaceUrl);
      if (!["http:", "https:"].includes(url.protocol)) throw new Error("launcher status did not return a workspace URL");
      return { runtime_ready: true, workspace_url: workspaceUrl };
    },
    dispatchCommand: async (command) => {
      const tools = createCompanyOsToolHandlers(await resolveCliClient(defaultCliAuth()));
      return tools.company_os_dispatch_command(command);
    },
  }).completion;
}
