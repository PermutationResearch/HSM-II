#!/usr/bin/env node

import { defaultCliAuth, type CliAuthService } from "./cli-client.js";
import { CLI_READ_TOOLS } from "./cli-mcp-scope.js";
import { resolveTerminalChatClient, verifyTerminalChatCompany } from "./terminal-chat-client.js";
import { startCompanyOsMcpStdio } from "./tool-definitions.js";

/** A manually opened OMP profile has read access through the current CLI session.
 * Governed work uses the host-issued broker grant and its private MCP profile. */
export async function startCliBoundOmpMcp(): Promise<void> {
  const auth = defaultCliAuth(false);
  const mcpAuth: CliAuthService = {
    login: (input) => auth.login(input),
    loginDevice: (input) => auth.loginDevice(input),
    status: () => auth.status(),
    logout: () => auth.logout(),
    access: (options) => auth.mcpAccess(options),
  };
  const { client, companyId } = await resolveTerminalChatClient(mcpAuth, process.env, { requireCliSession: true });
  await verifyTerminalChatCompany(client, companyId);
  await startCompanyOsMcpStdio({
    client,
    loadAuthFiles: false,
    toolScope: CLI_READ_TOOLS,
    reloadAuth: async () => {
      const refreshed = await resolveTerminalChatClient(mcpAuth, process.env, { requireCliSession: true });
      if (refreshed.companyId !== companyId || refreshed.client.apiBase !== client.apiBase) {
        throw new Error("Company OS CLI session changed; restart OMP to bind the new session");
      }
      client.bearerToken = refreshed.client.bearerToken;
      client.principalToken = refreshed.client.principalToken;
      client.principalCompanyId = refreshed.client.principalCompanyId;
      client.defaultCompanyId = refreshed.client.defaultCompanyId;
      client.actor = refreshed.client.actor;
    },
  });
}

await startCliBoundOmpMcp().catch((error: unknown) => {
  process.stderr.write(`Company OS OMP MCP: ${error instanceof Error ? error.message : String(error)}\n`);
  process.exitCode = 1;
});
