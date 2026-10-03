import { randomUUID } from "node:crypto";
import { execFile } from "node:child_process";
import { lstat, mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { promisify } from "node:util";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport } from "@modelcontextprotocol/sdk/client/stdio.js";

import type { CliAuthService } from "./cli-client.js";
import { resolveTerminalChatClient, verifyTerminalChatCompany } from "./terminal-chat-client.js";

const execFileAsync = promisify(execFile);
export const COMPANYOS_MCP_STDIO = {
  type: "stdio",
  command: "companyos",
  args: ["mcp", "serve", "--stdio"],
} as const;

export type OmpConnectResult = {
  host: "omp";
  company_id: string;
  company_name: string;
  principal: string;
  config: string;
  doctor: "passed";
  mcp_probe: "company_os_health+company_os_get_company";
  authority: "cli_read_only";
  next_step: string;
};

async function regularFile(path: string): Promise<string | undefined> {
  try {
    const stat = await lstat(path);
    if (!stat.isFile() || stat.isSymbolicLink()) throw new Error(`refusing unsafe OMP profile: ${path}`);
    return await readFile(path, "utf8");
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
    throw error;
  }
}

export async function writeOmpCompanyProfile(agentDir: string): Promise<string> {
  const directory = resolve(agentDir);
  await mkdir(directory, { recursive: true, mode: 0o700 });
  const dirStat = await lstat(directory);
  if (!dirStat.isDirectory() || dirStat.isSymbolicLink()) throw new Error(`refusing unsafe OMP agent directory: ${directory}`);
  const path = join(directory, "mcp.json");
  const raw = await regularFile(path);
  let document: Record<string, unknown> = {};
  if (raw !== undefined) {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error(`invalid OMP MCP profile: ${path}`);
    document = parsed as Record<string, unknown>;
  }
  const servers = document.mcpServers;
  if (servers !== undefined && (!servers || typeof servers !== "object" || Array.isArray(servers))) {
    throw new Error(`invalid OMP MCP servers: ${path}`);
  }
  const next = {
    ...document,
    mcpServers: {
      ...((servers as Record<string, unknown> | undefined) ?? {}),
      "company-os": COMPANYOS_MCP_STDIO,
    },
  };
  const temporary = join(dirname(path), `.mcp.json.${process.pid}.${randomUUID()}.tmp`);
  try {
    await writeFile(temporary, `${JSON.stringify(next, null, 2)}\n`, { encoding: "utf8", flag: "wx", mode: 0o600 });
    await rename(temporary, path);
  } catch (error) {
    const { unlink } = await import("node:fs/promises");
    await unlink(temporary).catch(() => {});
    throw error;
  }
  return path;
}

export async function probeOmpCompanyMcp(
  companyId: string,
): Promise<void> {
  const transport = new StdioClientTransport({
    command: COMPANYOS_MCP_STDIO.command, args: [...COMPANYOS_MCP_STDIO.args], stderr: "pipe",
  });
  const client = new Client({ name: "companyos-connect-omp", version: "1.0.0" });
  try {
    await client.connect(transport);
    const listed = await client.listTools();
    const names = new Set(listed.tools.map((tool) => tool.name));
    if (!names.has("company_os_health") || !names.has("company_os_get_company") || names.has("company_os_create_task")) {
      throw new Error("OMP profile did not expose the expected read-only Company OS tool set");
    }
    const health = await client.callTool({ name: "company_os_health", arguments: {} });
    if (health.isError) throw new Error("OMP MCP health was refused by the Company OS host");
    const result = await client.callTool({ name: "company_os_get_company", arguments: { company_id: companyId } });
    if (result.isError) throw new Error("OMP MCP company read was refused by the Company OS host");
  } finally {
    await client.close();
  }
}

export async function connectCompanyOsOmp(options: {
  auth: CliAuthService;
  agentDir?: string;
  env?: Record<string, string | undefined>;
  probe?: (companyId: string) => Promise<void>;
  doctor?: () => Promise<void>;
}): Promise<OmpConnectResult> {
  const env = options.env ?? process.env;
  let resolved: Awaited<ReturnType<typeof resolveTerminalChatClient>>;
  try {
    resolved = await resolveTerminalChatClient(options.auth, env, { requireCliSession: true });
  } catch (error) {
    if (error instanceof TypeError && /fetch failed/i.test(error.message)) {
      throw new Error("Company OS host is unreachable. Start or reconnect the host, then retry `companyos connect omp`.", { cause: error });
    }
    throw error;
  }
  const { client, companyId, session } = resolved;
  if (!session) throw new Error("An authorized Company OS CLI session is required for OMP connection");
  const companyName = await verifyTerminalChatCompany(client, companyId);
  await (options.probe ?? probeOmpCompanyMcp)(companyId);
  const config = await writeOmpCompanyProfile(options.agentDir ?? env.PI_CODING_AGENT_DIR ?? join(homedir(), ".omp", "agent"));
  await (options.doctor ?? (async () => {
    await execFileAsync("omp", ["plugin", "doctor"], {
      timeout: 120_000,
      maxBuffer: 512_000,
      env: { ...process.env, PI_CODING_AGENT_DIR: dirname(config) },
    });
  }))();
  return {
    host: "omp",
    company_id: companyId,
    company_name: companyName,
    principal: session.principal,
    config,
    doctor: "passed",
    mcp_probe: "company_os_health+company_os_get_company",
    authority: "cli_read_only",
    next_step: "Open omp for read-only Company OS tools. Governed runs require a Company OS host launch and run receipt.",
  };
}
