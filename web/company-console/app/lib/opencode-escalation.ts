/**
 * OpenCode CLI escalation when local gemma/smol worker times out or produces no tool evidence.
 */
import { spawn } from "node:child_process";
import path from "node:path";

export type OpenCodeEscalationResult = {
  ok: boolean;
  summary: string;
  escalated: boolean;
};

function repoRoot(): string {
  const fromEnv = (process.env.HSMII_HOME ?? process.env.HSM_REPO_ROOT ?? "").trim();
  if (fromEnv) return path.resolve(fromEnv);
  return path.resolve(process.cwd(), "../..");
}

export function openCodeEscalationEnabled(): boolean {
  return process.env.HSM_OPENCODE_ESCALATION === "1";
}

export async function tryOpenCodeEscalation(params: {
  taskPrompt: string;
  skillSlug: string;
  workdir?: string;
}): Promise<OpenCodeEscalationResult> {
  if (!openCodeEscalationEnabled()) {
    return { ok: false, summary: "", escalated: false };
  }

  const bin = (process.env.HSM_OPENCODE_BIN ?? "opencode").trim() || "opencode";
  const workdir = params.workdir?.trim() || repoRoot();
  const bounded = [
    `Company OS escalation (${params.skillSlug}).`,
    "Complete the task with real file edits and tests when applicable.",
    "Return a concise summary of what you changed.",
    "",
    params.taskPrompt.slice(0, 4000),
  ].join("\n");

  const timeoutMs = Math.max(60_000, Number(process.env.HSM_OPENCODE_TIMEOUT_MS ?? 600_000) || 600_000);

  const output = await new Promise<string>((resolve) => {
    const child = spawn(bin, ["run", bounded], {
      cwd: workdir,
      env: { ...process.env },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let out = "";
    let err = "";
    child.stdout?.on("data", (c) => {
      out += String(c);
    });
    child.stderr?.on("data", (c) => {
      err += String(c);
    });
    const timer = setTimeout(() => {
      child.kill("SIGTERM");
      resolve("");
    }, timeoutMs);
    child.on("close", () => {
      clearTimeout(timer);
      resolve((out || err).trim().slice(0, 8000));
    });
    child.on("error", () => {
      clearTimeout(timer);
      resolve("");
    });
  });

  if (!output) {
    return {
      ok: false,
      summary: "OpenCode escalation produced no output (CLI missing or timed out).",
      escalated: true,
    };
  }

  return {
    ok: true,
    summary: `OpenCode escalation:\n${output}`,
    escalated: true,
  };
}
