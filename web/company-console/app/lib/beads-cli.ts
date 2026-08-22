import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { resolve } from "node:path";
import type { JsonValue } from "@/app/lib/json-value";

const COMMAND_TIMEOUT_MS = 20_000;
const MAX_OUTPUT_BYTES = 8 * 1024 * 1024;
const MAX_ERROR_CHARS = 2_000;

export type BeadsCliResult = {
  ok: boolean;
  command: string;
  status: number | null;
  data?: JsonValue | null;
  error?: string;
  stderr?: string;
};

/** Locate the repo root that owns `.beads/` (same rule as the beads-viewer route). */
export function beadsRepoRoot(): string {
  const cwd = process.cwd();
  if (existsSync(resolve(cwd, ".beads")) || existsSync(resolve(cwd, "scripts", "company-os-up.sh"))) return cwd;
  const parent = resolve(cwd, "..", "..");
  if (existsSync(resolve(parent, ".beads")) || existsSync(resolve(parent, "scripts", "company-os-up.sh"))) {
    return parent;
  }
  return cwd;
}

function truncate(value: string, maxChars = MAX_ERROR_CHARS): string {
  return value.length > maxChars ? `${value.slice(0, maxChars)}...` : value;
}

/** Run a `br` subcommand with `--json` semantics and parse stdout as JSON. */
export function runBrJson(args: string[], cwd: string = beadsRepoRoot()): BeadsCliResult {
  const bin = process.env.HSM_BR_BIN?.trim() || "br";
  const display = [bin, ...args].join(" ");
  const result = spawnSync(bin, args, {
    cwd,
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
    timeout: COMMAND_TIMEOUT_MS,
  });
  if (result.error) {
    return { ok: false, command: display, status: result.status, error: result.error.message };
  }
  if (result.status !== 0) {
    return {
      ok: false,
      command: display,
      status: result.status,
      error: `command exited with status ${result.status}`,
      stderr: truncate(result.stderr ?? ""),
    };
  }
  const stdout = (result.stdout ?? "").trim();
  try {
    return {
      ok: true,
      command: display,
      status: result.status,
      data: stdout ? JSON.parse(stdout) : null,
    };
  } catch (error) {
    return {
      ok: false,
      command: display,
      status: result.status,
      error: error instanceof Error ? error.message : "failed to parse JSON output",
      stderr: truncate(result.stderr ?? ""),
    };
  }
}
