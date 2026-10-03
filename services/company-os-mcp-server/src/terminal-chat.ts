import { createInterface } from "node:readline";
import type { Readable, Writable } from "node:stream";

import { CompanyOsMcpApiError, type CompanyOsMcpClient } from "./client.js";

type AgentChatResponse = {
  error?: unknown;
  reply?: unknown;
  thread_id?: unknown;
};

type TerminalStream = Writable & { isTTY?: boolean; columns?: number };

const CSI = "\u001b[";
const FRAMES = ["◐", "◓", "◑", "◒"];

function tint(text: string, code: string, color: boolean): string {
  return color ? `${CSI}${code}m${text}${CSI}0m` : text;
}

function chatWidth(output: TerminalStream): number {
  return Math.max(32, Math.min(100, (output.columns ?? 80) - 6));
}

function safeText(value: string): string {
  return value.replace(/\r\n?/g, "\n").replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g, "");
}

function wrapLine(line: string, width: number): string[] {
  if (!line) return [""];
  const words = line.split(/\s+/);
  const rows: string[] = [];
  let row = "";
  for (const word of words) {
    if (!word) continue;
    if (row && row.length + word.length + 1 > width) {
      rows.push(row);
      row = "";
    }
    if (word.length > width) {
      if (row) rows.push(row);
      for (let offset = 0; offset < word.length; offset += width) {
        const part = word.slice(offset, offset + width);
        if (part.length === width) rows.push(part);
        else row = part;
      }
      continue;
    }
    row = row ? `${row} ${word}` : word;
  }
  if (row) rows.push(row);
  return rows.length ? rows : [""];
}

function renderReply(output: TerminalStream, reply: string, color: boolean): void {
  const width = chatWidth(output);
  output.write(`\n  ${tint("◆  COMPANY OS", "1;36", color)}\n`);
  let codeBlock = false;
  for (const rawLine of safeText(reply).trimEnd().split("\n")) {
    if (/^\s*```/.test(rawLine)) {
      codeBlock = !codeBlock;
      continue;
    }
    const heading = codeBlock ? null : rawLine.match(/^\s*#{1,6}\s+(.+)$/);
    const bullet = codeBlock ? null : rawLine.match(/^(\s*)[-*]\s+(.+)$/);
    const quote = codeBlock ? null : rawLine.match(/^\s*>\s?(.*)$/);
    const content = heading?.[1] ?? (bullet ? `• ${bullet[2]}` : quote ? `› ${quote[1]}` : rawLine);
    if (codeBlock) {
      output.write(`${tint("  │", "2", color)} ${tint(rawLine, "36", color)}\n`);
      continue;
    }
    for (const row of wrapLine(content.trim(), width)) {
      output.write(`${tint("  │", "2", color)} ${heading ? tint(row, "1", color) : row}\n`);
    }
  }
  output.write("\n");
}

function startWorking(output: TerminalStream, color: boolean): () => void {
  let frame = 0;
  const draw = () => {
    output.write(`\r${CSI}2K  ${tint(FRAMES[frame++ % FRAMES.length]!, "36", color)}  Company OS is working…`);
  };
  draw();
  const timer = setInterval(draw, 120);
  return () => {
    clearInterval(timer);
    output.write(`\r${CSI}2K`);
  };
}

function chatError(error: unknown, companyId: string): string {
  if (error instanceof CompanyOsMcpApiError && error.status === 401) {
    return `Selected company ${companyId} cannot authorize a chat turn. A signed-in owner or admin on an approved device must renew the CLI session with \`company-os login --company ${companyId}\`.`;
  }
  return error instanceof Error ? error.message : String(error);
}

export async function runTerminalChat(
  client: CompanyOsMcpClient,
  companyId: string,
  options: { companyName?: string; threadId?: string; input?: Readable; output?: Writable } = {},
): Promise<number> {
  const input = options.input ?? process.stdin;
  const output = (options.output ?? process.stdout) as TerminalStream;
  const interactive = Boolean((input as Readable & { isTTY?: boolean }).isTTY && output.isTTY);
  const color = interactive && !process.env.NO_COLOR && process.env.TERM !== "dumb";
  const prompt = interactive ? `  ${tint("❯", "1;36", color)} ` : "you> ";
  const terminal = createInterface({ input, output, prompt });
  let threadId = options.threadId;
  let inputClosed = false;
  let failed = false;
  terminal.once("close", () => { inputClosed = true; });

  if (interactive) {
    output.write(`\n  ${tint("COMPANY OS", "1;36", color)}  ${safeText(options.companyName ?? "AgentChat").trim()}\n`);
    output.write(`  ${tint("AgentChat", "2", color)}${threadId ? `  ·  ${tint(`thread ${threadId.slice(0, 8)}`, "2", color)}` : ""}\n`);
    output.write(`  ${tint("Enter to send  ·  /help for commands", "2", color)}\n\n`);
  } else {
    output.write("Company OS AgentChat host reachable. Type /exit to leave.\n");
    if (threadId) output.write(`Resuming thread ${threadId}.\n`);
    output.write("\n");
  }
  terminal.prompt();

  try {
    for await (const line of terminal) {
      const message = line.trim();
      if (message === "/exit" || message === "/quit") break;
      if (message === "/help") {
        output.write("\n  /exit  Leave chat\n  /thread  Show the current thread ID\n  /help  Show commands\n\n");
        if (!inputClosed) terminal.prompt();
        continue;
      }
      if (message === "/thread") {
        output.write(`\n  ${threadId ? `Thread ${threadId}` : "A thread starts with your first message."}\n\n`);
        if (!inputClosed) terminal.prompt();
        continue;
      }
      if (!message) {
        if (!inputClosed) terminal.prompt();
        continue;
      }

      terminal.setPrompt("");
      terminal.pause();
      const stopWorking = interactive ? startWorking(output, color) : undefined;
      try {
        const response = await client.post<AgentChatResponse>(
          `/api/company/companies/${encodeURIComponent(companyId)}/agent-chat`,
          { message, ...(threadId ? { thread_id: threadId } : {}) },
          { principalCompanyId: companyId },
        );
        if (typeof response.thread_id === "string" && response.thread_id) {
          if (!interactive && response.thread_id !== threadId) output.write(`thread ${response.thread_id}\n`);
          threadId = response.thread_id;
        }
        if (typeof response.reply !== "string") {
          throw new Error(typeof response.error === "string" ? response.error : "Company OS returned no chat reply");
        }
        stopWorking?.();
        if (interactive) renderReply(output, response.reply, color);
        else output.write(`${response.reply}\n\n`);
      } catch (error) {
        stopWorking?.();
        failed = true;
        const detail = chatError(error, companyId);
        if (interactive) {
          output.write(`\n  ${tint("!  Chat paused", "1;31", color)}\n`);
          for (const row of wrapLine(safeText(detail), chatWidth(output))) output.write(`  ${row}\n`);
          output.write("\n");
        }
        else output.write(`\nCompany OS chat error: ${detail}\n\n`);
      }
      terminal.setPrompt(prompt);
      terminal.resume();
      if (!inputClosed) terminal.prompt();
    }
  } catch (error) {
    if (!inputClosed || !(error instanceof Error) || error.message !== "readline was closed") throw error;
  } finally {
    terminal.close();
  }
  return failed ? 1 : 0;
}
