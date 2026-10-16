import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport, getDefaultEnvironment } from "@modelcontextprotocol/sdk/client/stdio.js";
import type { CallToolResult, Tool } from "@modelcontextprotocol/sdk/types.js";
import type { OutsideAgentConfig, OutsideAgentGrant } from "./outside-agent-config.js";

export interface OutsideAgentDesktop {
  listTools(): Promise<Tool[]>;
  callTool(name: string, args: Record<string, unknown>): Promise<CallToolResult>;
  close(): Promise<void>;
}

export async function connectOutsideAgentDesktop(config: OutsideAgentConfig, grant?: OutsideAgentGrant): Promise<OutsideAgentDesktop> {
  const env = getDefaultEnvironment();
  if (config.ipcPort) env.ZERON_IPC_PORT = config.ipcPort;
  if (grant) env.ZERON_OUTSIDE_AGENT_GRANT = JSON.stringify(grant);
  const transport = new StdioClientTransport({ command: config.desktopExecutable, args: ["mcp"], env, stderr: "ignore" });
  const client = new Client({ name: "company-os-outside-agent-bridge", version: "1.0.0" });
  try {
    await client.connect(transport);
    const guard = client.getServerCapabilities()?.experimental?.companyOsOutsideAgentGrants;
    if (!guard || !("version" in guard) || guard.version !== 1) {
      throw new Error("The configured desktop executable must be rebuilt with outside-agent grant enforcement");
    }
  } catch (error) {
    await client.close();
    await transport.close();
    throw error;
  }
  return {
    async listTools() {
      const tools: Tool[] = [];
      let cursor: string | undefined;
      for (let page = 0; page < 10; page++) {
        const result = await client.listTools(cursor ? { cursor } : undefined);
        tools.push(...result.tools);
        if (!result.nextCursor) return tools;
        cursor = result.nextCursor;
      }
      throw new Error("Desktop tool catalog exceeded page limit");
    },
    async callTool(name, args) {
      return await client.callTool({ name, arguments: args }, undefined, { timeout: 120_000 }) as CallToolResult;
    },
    async close() { await client.close(); },
  };
}

export async function discoverOutsideAgentDevice(config: OutsideAgentConfig): Promise<string> {
  const desktop = await connectOutsideAgentDesktop(config);
  try {
    const result = await desktop.callTool("whoami", {});
    const content = result.content.find((block) => block.type === "text");
    const value = content?.type === "text" ? JSON.parse(content.text) as { localDeviceId?: unknown } : undefined;
    if (result.isError || typeof value?.localDeviceId !== "string" || !value.localDeviceId) {
      throw new Error("Could not identify the local desktop device");
    }
    if (config.deviceId && config.deviceId !== value.localDeviceId) throw new Error("Configured desktop device does not match local desktop");
    return value.localDeviceId;
  } finally { await desktop.close(); }
}
