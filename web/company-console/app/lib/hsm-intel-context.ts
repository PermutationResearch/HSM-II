/**
 * Optional intel prefixes (codegraph, graphjin, graphify, osiris) for console worker dispatch.
 * Canonical assembly: scripts/lib/hsm_intel_context.py prefix
 */
import { spawn } from "node:child_process";
import path from "node:path";
import { createStructuredLogger } from "@/app/lib/structured-logger";

const log = createStructuredLogger("hsm-intel-context");

function repoRoot(): string {
  const fromEnv = (process.env.HSMII_HOME ?? process.env.HSM_REPO_ROOT ?? "").trim();
  if (fromEnv) return path.resolve(fromEnv);
  return path.resolve(process.cwd(), "../..");
}

function pythonBin(): string {
  return (process.env.HSM_PYTHON ?? process.env.PYTHON ?? "python3").trim() || "python3";
}

const MAX_INTEL_CONTEXT_OUTPUT_CHARS = 24_000;
const MAX_INTEL_CONTEXT_STDERR_CHARS = 4_000;

function appendCapped(current: string, chunk: string | Uint8Array, maxChars: number): string {
  if (current.length >= maxChars) return current;
  return (current + String(chunk)).slice(0, maxChars);
}

async function runIntelScript(args: string[], timeoutMs: number): Promise<string> {
  const script = path.join(repoRoot(), "scripts/lib/hsm_intel_context.py");
  return new Promise((resolve) => {
    const child = spawn(pythonBin(), [script, ...args], {
      cwd: repoRoot(),
      env: { ...process.env },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let out = "";
    let err = "";
    child.stdout?.on("data", (c) => {
      out = appendCapped(out, c, MAX_INTEL_CONTEXT_OUTPUT_CHARS);
    });
    child.stderr?.on("data", (c) => {
      err = appendCapped(err, c, MAX_INTEL_CONTEXT_STDERR_CHARS);
    });
    const timer = setTimeout(() => {
      child.kill("SIGTERM");
      resolve("");
    }, timeoutMs);
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code === 0 && out.trim()) resolve(out.trim());
      else {
        if (err.trim() && process.env.HSM_INTEL_CONTEXT_DEBUG === "1") {
          log.warn("intel_prefix_error", { error: err.slice(0, 400) });
        }
        resolve("");
      }
    });
    child.on("error", () => {
      clearTimeout(timer);
      resolve("");
    });
  });
}

export async function buildIntelContextPrefix(params: {
  skillSlug: string;
  companyId: string;
  query: string;
  workspaceRoot?: string;
}): Promise<string> {
  const timeout = Math.max(5000, Number(process.env.HSM_INTEL_CONTEXT_TIMEOUT_MS ?? 20_000) || 20_000);
  const args = [
    "prefix",
    "--skill-slug",
    params.skillSlug,
    "--company-id",
    params.companyId,
    "--query",
    params.query.slice(0, 2000),
  ];
  if (params.workspaceRoot?.trim()) {
    args.push("--root", params.workspaceRoot.trim());
  }
  return runIntelScript(args, timeout);
}
