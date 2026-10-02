import { createInterface } from "node:readline";
import type { Readable, Writable } from "node:stream";

import type { CompanyOsMcpClient } from "./client.js";

type AgentChatResponse = {
  error?: unknown;
  reply?: unknown;
  thread_id?: unknown;
};

export async function runTerminalChat(
  client: CompanyOsMcpClient,
  companyId: string,
  options: { threadId?: string; input?: Readable; output?: Writable } = {},
): Promise<number> {
  const input = options.input ?? process.stdin;
  const output = options.output ?? process.stdout;
  const terminal = createInterface({ input, output, prompt: "you> " });
  let threadId = options.threadId;
  let inputClosed = false;
  terminal.once("close", () => { inputClosed = true; });

  output.write("Connected to the Company OS AgentChat host. Type /exit to leave.\n");
  if (threadId) output.write(`Resuming thread ${threadId}.\n`);
  output.write("\n");
  terminal.prompt();

  try {
    for await (const line of terminal) {
      const message = line.trim();
      if (message === "/exit" || message === "/quit") break;
      if (!message) {
        if (!inputClosed) terminal.prompt();
        continue;
      }

      terminal.setPrompt("");
      try {
        const response = await client.post<AgentChatResponse>(
          `/api/company/companies/${encodeURIComponent(companyId)}/agent-chat`,
          { message, ...(threadId ? { thread_id: threadId } : {}) },
          { principalCompanyId: companyId },
        );
        if (typeof response.thread_id === "string" && response.thread_id) {
          threadId = response.thread_id;
          output.write(`thread ${threadId}\n`);
        }
        if (typeof response.reply !== "string") {
          throw new Error(typeof response.error === "string" ? response.error : "Company OS returned no chat reply");
        }
        output.write(`${response.reply}\n\n`);
      } catch (error) {
        output.write(`\nCompany OS chat error: ${error instanceof Error ? error.message : String(error)}\n\n`);
      }
      terminal.setPrompt("you> ");
      if (!inputClosed) terminal.prompt();
    }
  } catch (error) {
    if (!inputClosed || !(error instanceof Error) || error.message !== "readline was closed") throw error;
  } finally {
    terminal.close();
  }
  return 0;
}
