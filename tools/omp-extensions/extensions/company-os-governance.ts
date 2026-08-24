import { spawn } from "node:child_process";
import type {
  ExtensionAPI,
  ToolCallEvent,
  ToolCallEventResult,
  ToolResultEvent,
  ToolResultEventResult,
} from "@earendil-works/pi-coding-agent";

const MAX_OUTPUT_BYTES = 1_048_576;

type GuardResult = {
  allowed?: boolean;
  settled?: boolean;
  reason?: string;
};

function isBoundedCompanyOsEval(event: ToolCallEvent): boolean {
  if (event.toolName.trim().toLowerCase() !== "eval") return false;
  if (!event.input || typeof event.input !== "object" || Array.isArray(event.input)) return false;
  const input = event.input as Record<string, unknown>;
  if (input.language !== "py" || typeof input.code !== "string") return false;
  const lines = input.code.trim().split(/\r?\n/).map((line) => line.trim());
  if (lines.length !== 2 || lines.some((line) => !line)) return false;
  const assignment = lines[0].match(
    /^([A-Za-z_][A-Za-z0-9_]*) = tool\.(?:mcp__company_os_|company_os_)([A-Za-z0-9_]+)\((.+)\)$/,
  );
  const sink = lines[1].match(/^(?:display|print)\(([A-Za-z_][A-Za-z0-9_]*)\)$/);
  if (!assignment || !sink || assignment[1] !== sink[1]) return false;
  try {
    const args = JSON.parse(assignment[3]);
    return args !== null && typeof args === "object" && !Array.isArray(args);
  } catch {
    return false;
  }
}

function requiredEnvironment(name: string): string {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`missing governed native-action environment: ${name}`);
  return value;
}

async function invokeGuard(phase: "pre" | "post", payload: Record<string, unknown>): Promise<GuardResult> {
  const python = process.env.HSM_COMPANY_OS_NATIVE_GUARD_PYTHON?.trim() || "python3";
  const hook = requiredEnvironment("HSM_COMPANY_OS_NATIVE_GUARD_HOOK");
  return await new Promise<GuardResult>((resolve, reject) => {
    const child = spawn(python, [hook, phase, "--protocol", "json"], {
      env: process.env,
      stdio: ["pipe", "pipe", "pipe"],
    });
    const stdout: Buffer[] = [];
    const stderr: Buffer[] = [];
    let size = 0;
    const collect = (chunks: Buffer[], chunk: Buffer) => {
      size += chunk.length;
      if (size > MAX_OUTPUT_BYTES) {
        child.kill();
        reject(new Error("Company OS native-action guard output exceeded 1 MiB"));
        return;
      }
      chunks.push(chunk);
    };
    child.stdout.on("data", (chunk: Buffer) => collect(stdout, chunk));
    child.stderr.on("data", (chunk: Buffer) => collect(stderr, chunk));
    child.on("error", reject);
    child.on("close", (code) => {
      const diagnostic = Buffer.concat(stderr).toString("utf8").trim();
      if (code !== 0) {
        reject(new Error(diagnostic || `Company OS native-action guard exited ${code}`));
        return;
      }
      try {
        const result = JSON.parse(Buffer.concat(stdout).toString("utf8"));
        if (!result || typeof result !== "object") throw new Error("guard response is not an object");
        resolve(result as GuardResult);
      } catch (error) {
        reject(new Error(`Company OS native-action guard returned invalid JSON: ${String(error)}`));
      }
    });
    child.stdin.end(JSON.stringify(payload));
  });
}

function callPayload(
  event: ToolCallEvent,
  activeParentToolUseIds: readonly string[],
): Record<string, unknown> {
  return {
    tool_use_id: event.toolCallId,
    tool_name: event.toolName,
    tool_input: event.input,
    cwd: process.cwd(),
    active_parent_tool_use_ids: [...activeParentToolUseIds],
  };
}

function resultPayload(event: ToolResultEvent): Record<string, unknown> {
  return {
    tool_use_id: event.toolCallId,
    tool_name: event.toolName,
    tool_input: event.input,
    cwd: process.cwd(),
    tool_response: { content: event.content, details: event.details },
    is_error: event.isError,
  };
}

export default function companyOsGovernanceExtension(pi: ExtensionAPI) {
  const activeBoundedWrappers = new Set<string>();

  pi.on("tool_call", async (event: ToolCallEvent): Promise<ToolCallEventResult | undefined> => {
    try {
      const result = await invokeGuard("pre", callPayload(event, [...activeBoundedWrappers]));
      if (result.allowed === true) {
        if (isBoundedCompanyOsEval(event)) activeBoundedWrappers.add(event.toolCallId);
        return undefined;
      }
      return {
        block: true,
        reason: result.reason || "Company OS did not authorize this exact native action",
      };
    } catch (error) {
      return { block: true, reason: `Company OS governance unavailable: ${String(error)}` };
    }
  });

  pi.on("tool_result", async (event: ToolResultEvent): Promise<ToolResultEventResult | undefined> => {
    try {
      const result = await invokeGuard("post", resultPayload(event));
      if (result.settled === true) return undefined;
      throw new Error(result.reason || "Company OS did not settle the exact native action");
    } catch (error) {
      return {
        isError: true,
        content: [
          {
            type: "text",
            text: `Company OS governance settlement failed closed: ${String(error)}`,
          },
        ],
      };
    } finally {
      activeBoundedWrappers.delete(event.toolCallId);
    }
  });
}
