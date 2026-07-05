import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { NextResponse } from "next/server";

const execFileAsync = promisify(execFile);
const MAX_LOG_BYTES = 12_000;

type SandboxRow = {
  id: string;
  image: string;
  task_id: string | null;
  agent: string | null;
  status: string;
  exit_status: string | null;
  logs: string;
};

function parseContainerList(raw: string): Array<Record<string, unknown>> {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  try {
    const parsed = JSON.parse(trimmed);
    if (Array.isArray(parsed)) return parsed as Array<Record<string, unknown>>;
    if (parsed && typeof parsed === "object") return [parsed as Record<string, unknown>];
  } catch {
    return trimmed
      .split("\n")
      .map((line) => {
        try {
          return JSON.parse(line) as Record<string, unknown>;
        } catch {
          return null;
        }
      })
      .filter((row): row is Record<string, unknown> => !!row);
  }
  return [];
}

function pickString(row: Record<string, unknown>, keys: string[]): string | null {
  for (const key of keys) {
    const value = row[key];
    if (typeof value === "string" && value.trim()) return value;
    if (typeof value === "number") return String(value);
  }
  return null;
}

async function logsFor(id: string) {
  try {
    const { stdout, stderr } = await execFileAsync("container", ["logs", id], {
      timeout: 2_500,
      maxBuffer: MAX_LOG_BYTES,
    });
    return `${stdout}${stderr ? `\nstderr:\n${stderr}` : ""}`.slice(-MAX_LOG_BYTES);
  } catch (error) {
    const message = error instanceof Error ? error.message : "logs unavailable";
    return message.slice(0, 800);
  }
}

export async function GET() {
  const provider = process.env.HSM_SANDBOX_PROVIDER ?? "unset";
  try {
    const { stdout } = await execFileAsync("container", ["list", "--format", "json"], {
      timeout: 3_000,
      maxBuffer: 128_000,
    });
    const rows = parseContainerList(stdout);
    const active = await Promise.all(
      rows.map(async (row): Promise<SandboxRow> => {
        const id = pickString(row, ["id", "ID", "container_id", "name", "Name"]) ?? "unknown";
        const image = pickString(row, ["image", "Image"]) ?? "unknown image";
        return {
          id,
          image,
          task_id: pickString(row, ["task_id", "Task", "task"]),
          agent: pickString(row, ["agent", "agent_id", "Agent"]),
          status: pickString(row, ["status", "Status", "state", "State"]) ?? "unknown",
          exit_status: pickString(row, ["exit_status", "exitCode", "ExitCode"]),
          logs: id === "unknown" ? "" : await logsFor(id),
        };
      }),
    );

    return NextResponse.json(
      {
        provider,
        selected: provider === "apple_container",
        active_sandboxes: active,
        install: ["brew install container", "brew install lazycontainer"],
      },
      { headers: { "Cache-Control": "no-store" } },
    );
  } catch (error) {
    const message = error instanceof Error ? error.message : "container CLI unavailable";
    return NextResponse.json(
      {
        provider,
        selected: provider === "apple_container",
        active_sandboxes: [],
        error: message,
        install: ["brew install container", "brew install lazycontainer"],
      },
      { headers: { "Cache-Control": "no-store" } },
    );
  }
}
