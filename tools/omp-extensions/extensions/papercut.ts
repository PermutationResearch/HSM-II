import type { ExtensionAPI, ExtensionCommandContext } from "@earendil-works/pi-coding-agent";
import { appendFile, mkdir } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";

const papercutSchema = {
  type: "object",
  additionalProperties: false,
  required: ["summary"],
  properties: {
    summary: {
      type: "string",
      description: "Short description of the dead-end, broken tool, or flaky command.",
    },
    context: {
      type: "string",
      description: "Optional evidence or workaround. Never include credentials or secrets.",
    },
    category: {
      type: "string",
      enum: ["dead-end", "broken-tool", "flaky-command", "friction", "other"],
    },
  },
} as const;

type PapercutParams = {
  summary: string;
  context?: string;
  category?: "dead-end" | "broken-tool" | "flaky-command" | "friction" | "other";
};

function agentDir(): string {
  return process.env.PI_CODING_AGENT_DIR || join(homedir(), ".omp", "agent");
}

function normalize(value: string, limit: number): string {
  return value.replace(/\s+/g, " ").trim().slice(0, limit);
}

async function recordPapercut(params: PapercutParams, cwd: string): Promise<string> {
  const summary = normalize(params.summary, 500);
  if (!summary) throw new Error("papercut requires a non-empty summary");

  const path = process.env.HSM_PAPERCUT_FILE || join(agentDir(), "papercuts.md");
  const category = params.category ?? "friction";
  const context = params.context ? normalize(params.context, 2_000) : "";
  const detail = context ? `\n  - Context: ${context}` : "";
  const entry = `- ${new Date().toISOString()} [${category}] ${summary}${detail}\n  - Working directory: ${cwd}\n`;

  await mkdir(dirname(path), { recursive: true });
  await appendFile(path, entry, { encoding: "utf8", mode: 0o600 });
  return path;
}

export default function papercutExtension(pi: ExtensionAPI) {
  pi.registerTool({
    name: "papercut",
    label: "papercut",
    description:
      "Record a dead-end, broken tool, flaky command, or recurring friction immediately. Never put credentials or secrets in a papercut.",
    parameters: papercutSchema,
    async execute(_toolCallId, params: PapercutParams, _signal, _onUpdate, ctx) {
      const path = await recordPapercut(params, ctx.cwd);
      return { content: [{ type: "text" as const, text: `Recorded papercut in ${path}` }] };
    },
  });

  pi.registerCommand("papercut", {
    description: "Record friction without interrupting the current task",
    handler: async (args: string, ctx: ExtensionCommandContext) => {
      const summary = args.trim();
      if (!summary) {
        ctx.ui.notify("Usage: /papercut <what failed or wasted time>", "warning");
        return;
      }
      const path = await recordPapercut({ summary, category: "friction" }, ctx.cwd);
      ctx.ui.notify(`Recorded papercut in ${path}`, "info");
    },
  });
}
