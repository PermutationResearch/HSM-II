/**
 * Meta-harness smol_code only — scripts/meta-harness/smol_code_turn.py (explicit Ollama lane).
 * Console uses execute-worker + rlm_repl; do not import from agent-chat-server.
 */
import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";

import { UPSTREAM } from "@/app/lib/agent-chat-server";
import type { ExecutionMode } from "@/app/lib/runtime-contract";

export type SmolCodeTurnResult = {
  ok: boolean;
  reply: string;
  finalized: boolean;
  toolCalls: number;
  executionMode: ExecutionMode;
  lines: Array<Record<string, unknown>>;
  error?: string;
};

function repoRoot(): string {
  const fromEnv = (process.env.HSMII_HOME ?? process.env.HSM_REPO_ROOT ?? "").trim();
  if (fromEnv) return path.resolve(fromEnv);
  return path.resolve(process.cwd(), "../..");
}

function chatModel(): string {
  return (
    (process.env.HSM_AGENT_CHAT_MODEL ?? "").trim() ||
    (process.env.OLLAMA_MODEL ?? "").trim() ||
    "qwen3.5:4b"
  );
}

function smolCodeEnv(): NodeJS.ProcessEnv {
  return {
    ...process.env,
    HSM_URL: UPSTREAM,
    HSM_CONSOLE_URL: UPSTREAM,
    HSM_AGENT_CHAT_MODEL: chatModel(),
    OLLAMA_MODEL: chatModel(),
    HSM_CODE_AGENT_USE_SMOLAGENTS: process.env.HSM_CODE_AGENT_USE_SMOLAGENTS ?? "0",
    HSM_CODE_AGENT_MAX_STEPS: process.env.HSM_CODE_AGENT_MAX_STEPS ?? "6",
    PYTHONPATH: [
      path.join(repoRoot(), "scripts/meta-harness"),
      process.env.PYTHONPATH ?? "",
    ]
      .filter(Boolean)
      .join(path.delimiter),
  };
}

export async function runSmolCodeWorkerTurn(params: {
  companyId: string;
  taskId: string;
  persona: string;
  prompt: string;
}): Promise<SmolCodeTurnResult> {
  const root = repoRoot();
  const script = path.join(root, "scripts/meta-harness/smol_code_turn.py");
  const py = (process.env.HSM_PYTHON ?? process.env.PYTHON ?? "python3").trim() || "python3";
  const tmpDir = await mkdtemp(path.join(os.tmpdir(), "hsm-smol-"));
  const outPath = path.join(tmpDir, "turn.ndjson");

  const args = [
    script,
    "--company-id",
    params.companyId,
    "--task-id",
    params.taskId,
    "--persona",
    params.persona,
    "--prompt",
    params.prompt,
    "--out",
    outPath,
  ];

  const exitCode = await new Promise<number>((resolve) => {
    const child = spawn(py, args, {
      cwd: root,
      env: smolCodeEnv(),
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stderr = "";
    child.stderr?.on("data", (c) => {
      stderr += String(c);
    });
    const budgetMs = Math.max(
      60_000,
      Number(process.env.HSM_OPERATOR_WORKER_TIMEOUT_SEC ?? 600) * 1000 || 600_000,
    );
    const timer = setTimeout(() => {
      child.kill("SIGTERM");
      resolve(124);
    }, budgetMs);
    child.on("close", (code) => {
      clearTimeout(timer);
      resolve(code ?? 1);
    });
    child.on("error", () => {
      clearTimeout(timer);
      resolve(127);
    });
  });

  let lines: Array<Record<string, unknown>> = [];
  try {
    const raw = await readFile(outPath, "utf8");
    for (const line of raw.split("\n")) {
      const t = line.trim();
      if (!t) continue;
      try {
        lines.push(JSON.parse(t) as Record<string, unknown>);
      } catch {
        /* skip */
      }
    }
  } catch {
    lines = [];
  } finally {
    await rm(tmpDir, { recursive: true, force: true }).catch(() => undefined);
  }

  const done = [...lines].reverse().find((r) => r.type === "done") as
    | {
        ok?: boolean;
        reply?: string;
        finalized?: boolean;
        tool_calls?: number;
      }
    | undefined;

  if (exitCode === 124) {
    return {
      ok: false,
      reply: "",
      finalized: false,
      toolCalls: 0,
      executionMode: "smol_code",
      lines,
      error: `smol_code timed out (exit ${exitCode})`,
    };
  }

  const toolCalls = typeof done?.tool_calls === "number" ? done.tool_calls : 0;
  const reply = typeof done?.reply === "string" ? done.reply : "";
  const finalized = done?.finalized === true;
  const ok = done?.ok === true || (finalized && toolCalls > 0);

  return {
    ok,
    reply: reply || (ok ? "smol_code completed" : ""),
    finalized,
    toolCalls,
    executionMode: "smol_code",
    lines,
    error: ok ? undefined : `smol_code failed (exit ${exitCode})`,
  };
}

/** Push run-telemetry so dispatchSkillToWorker polling sees terminal state. */
export async function postSmolCodeTelemetry(params: {
  taskId: string;
  reply: string;
  toolCalls: number;
  success: boolean;
}): Promise<void> {
  const status = params.success ? "success" : "error";
  const log = `worker reply: ${params.reply}\nexecution_mode=smol_code model=${chatModel()}\n`;
  await fetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(params.taskId)}/run-telemetry`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      run_status: status,
      tool_calls: params.toolCalls,
      log_append: log,
      clear_log: false,
    }),
  }).catch(() => undefined);
}
