import { spawn } from "node:child_process";
import type {
  ExtensionAPI,
  ToolCallEvent,
  ToolCallEventResult,
  ToolResultEvent,
  ToolResultEventResult,
} from "@earendil-works/pi-coding-agent";
import { recordToolEvidence } from "./company-os-run-evidence.js";

const MAX_OUTPUT_BYTES = 1_048_576;

type GuardResult = {
  allowed?: boolean;
  settled?: boolean;
  outcome?: "success" | "error";
  tool_name?: string;
  nested_transport?: boolean;
  server_transport?: boolean;
  reason?: string;
  denial_ref?: unknown;
  local_only?: boolean;
  action_id?: string;
  authorization_receipt_id?: string;
  receipt_event_id?: string;
};

const DENIAL_REF_SCHEMA = "hsm.company_os.native_action_denial_ref.v1";
const DENIAL_REF_PREFIX = "Company-OS-Denial-Ref: ";

function hostToolName(value: string): string {
  if (value.startsWith("mcp__company_os__")) {
    const name = value.slice("mcp__company_os__".length);
    return name.startsWith("company_os_") ? name : "company_os_" + name;
  }
  if (value.startsWith("mcp__company_os_")) return value.slice("mcp__".length);
  return value;
}

function boundedDenialReason(result: GuardResult): string {
  const fallback = result.reason || "Company OS did not authorize this exact native action";
  const value = result.denial_ref;
  if (!value || typeof value !== "object" || Array.isArray(value)) return fallback;
  const ref = value as Record<string, unknown>;
  const bounded = (name: string, max: number) => {
    const field = ref[name];
    return typeof field === "string" && field.length > 0 && field.length <= max ? field : undefined;
  };
  const normalized = {
    schema: bounded("schema", 128),
    decision: bounded("decision", 32),
    company_id: bounded("company_id", 64),
    run_id: bounded("run_id", 64),
    action_id: bounded("action_id", 64),
    binding_digest: bounded("binding_digest", 80),
    receipt_event_id: bounded("receipt_event_id", 128),
  };
  if (
    normalized.schema !== DENIAL_REF_SCHEMA ||
    normalized.decision !== "deny" ||
    !normalized.company_id ||
    !normalized.run_id ||
    !normalized.action_id ||
    !normalized.binding_digest?.match(/^sha256:[a-f0-9]{64}$/) ||
    !normalized.receipt_event_id
  )
    return fallback;
  const encoded = JSON.stringify(normalized);
  if (encoded.length > 1024) return fallback;
  return `${fallback.slice(0, 2048)}\n${DENIAL_REF_PREFIX}${encoded}`;
}

function isBoundedCompanyOsEval(event: ToolCallEvent): boolean {
  if (event.toolName.trim().toLowerCase() !== "eval") return false;
  if (!event.input || typeof event.input !== "object" || Array.isArray(event.input)) return false;
  const input = event.input as Record<string, unknown>;
  if (input.language !== "py" || typeof input.code !== "string" || "cells" in input) return false;
  const invocation = (assignmentLine: string, sinkLine: string) => {
    // Mirror the Python guard, including OMP's async MCP eval namespace.
    const assignment = assignmentLine.match(
      /^([A-Za-z_][A-Za-z0-9_]*) = (?:(?:await )?tool\.((?:mcp__company_os_|company_os_)[A-Za-z0-9_]+)|await company_os\.([a-z][a-z0-9_]*))\((.*)\)$/,
    );
    const sink = sinkLine.match(/^(?:display|print)\(([A-Za-z_][A-Za-z0-9_]*)\)$/);
    if (!assignment || !sink || assignment[1] !== sink[1]) return undefined;
    try {
      const args = JSON.parse(assignment[4] || "{}");
      if (args === null || typeof args !== "object" || Array.isArray(args)) return undefined;
      return { rawTool: assignment[2] ?? "company_os_" + assignment[3] };
    } catch {
      return undefined;
    }
  };
  const lines = input.code.trim().split(/\r?\n/);
  if (lines.length === 2) return invocation(lines[0], lines[1]) !== undefined;
  if (
    lines.length !== 5 ||
    lines[0] !== "try:" ||
    !lines[1].startsWith("    ") ||
    !lines[2].startsWith("    ") ||
    !lines[4].startsWith("    ")
  )
    return false;
  const parsed = invocation(lines[1].slice(4), lines[2].slice(4));
  const exception = lines[3].match(/^except Exception as ([A-Za-z_][A-Za-z0-9_]*):$/);
  if (!parsed || !exception) return false;
  const errorVariable = exception[1];
  return (
    lines[4].slice(4) ===
    `print("${parsed.rawTool} unavailable:", type(${errorVariable}).__name__, str(${errorVariable})[:300])`
  );
}

function requiredEnvironment(name: string): string {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`missing governed native-action environment: ${name}`);
  return value;
}

async function invokeGuard(
  phase: "pre" | "post",
  payload: Record<string, unknown>,
): Promise<GuardResult> {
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
        if (!result || typeof result !== "object")
          throw new Error("guard response is not an object");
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
  const blockedBeforeExecution = new Set<string>();
  const authorized = new Map<string, { actionId: string; receiptId: string }>();

  pi.on("tool_call", async (event: ToolCallEvent): Promise<ToolCallEventResult | undefined> => {
    try {
      const result = await invokeGuard("pre", callPayload(event, [...activeBoundedWrappers]));
      if (result.allowed === true) {
        if (process.env.HSM_COMPANY_OS_TUI_EVIDENCE === "1" && !result.local_only) {
          if (!result.action_id || !result.authorization_receipt_id) {
            throw new Error("governed tool authorization lacks its host receipt");
          }
          authorized.set(event.toolCallId, {
            actionId: result.action_id,
            receiptId: result.authorization_receipt_id,
          });
        }
        if (isBoundedCompanyOsEval(event)) activeBoundedWrappers.add(event.toolCallId);
        return undefined;
      }
      blockedBeforeExecution.add(event.toolCallId);
      if (
        process.env.HSM_COMPANY_OS_TUI_EVIDENCE === "1" &&
        result.denial_ref &&
        typeof result.denial_ref === "object" &&
        !Array.isArray(result.denial_ref)
      ) {
        const ref = result.denial_ref as Record<string, unknown>;
        if (typeof ref.action_id === "string" && typeof ref.receipt_event_id === "string") {
          await recordToolEvidence({
            phase: "denied",
            name: hostToolName(event.toolName),
            actionId: ref.action_id,
            authorizationReceiptId: ref.receipt_event_id,
            toolInput: event.input,
          });
        }
      }
      return {
        block: true,
        reason: boundedDenialReason(result),
      };
    } catch (error) {
      blockedBeforeExecution.add(event.toolCallId);
      return { block: true, reason: `Company OS governance unavailable: ${String(error)}` };
    }
  });

  pi.on(
    "tool_result",
    async (event: ToolResultEvent): Promise<ToolResultEventResult | undefined> => {
      if (blockedBeforeExecution.delete(event.toolCallId)) {
        activeBoundedWrappers.delete(event.toolCallId);
        authorized.delete(event.toolCallId);
        return undefined;
      }
      try {
        const result = await invokeGuard("post", resultPayload(event));
        if (result.settled === true) {
          const wrapper = activeBoundedWrappers.has(event.toolCallId);
          if (
            wrapper &&
            result.outcome !== "error" &&
            (result.outcome !== "success" || !result.nested_transport)
          ) {
            throw new Error("Company OS wrapper lacks confirmed transport evidence");
          }
          const link = authorized.get(event.toolCallId);
          // Nested extension calls already emitted the one tool event. A direct
          // MCP server transport instead returns its receipt through the wrapper.
          const alreadyRecorded = wrapper && result.nested_transport && !result.server_transport;
          if (link && !alreadyRecorded) {
            if (!result.receipt_event_id || result.action_id !== link.actionId) {
              throw new Error("governed tool settlement lacks the matching host receipt");
            }
            await recordToolEvidence({
              phase: event.isError || result.outcome === "error" ? "failed" : "completed",
              name: result.tool_name ?? hostToolName(event.toolName),
              actionId: link.actionId,
              authorizationReceiptId: link.receiptId,
              settlementReceiptId: result.receipt_event_id,
              toolInput: event.input,
              toolOutput: { content: event.content, details: event.details },
            });
          }
          if (result.outcome === "error" && !event.isError) {
            throw new Error(
              result.nested_transport
                ? "Company OS nested transport failed"
                : "Company OS action did not complete through an authorized transport",
            );
          }
          return undefined;
        }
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
        authorized.delete(event.toolCallId);
      }
    },
  );
}
