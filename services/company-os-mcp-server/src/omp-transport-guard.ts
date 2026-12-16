import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";

type GuardReply = Record<string, unknown>;

function invoke(
  python: string,
  hook: string,
  phase: "transport-pre" | "post",
  body: object,
): Promise<GuardReply> {
  return new Promise((resolve, reject) => {
    const input = JSON.stringify(body);
    // Neither the host grant nor the tool arguments belong in argv or errors.
    const failed = () => reject(new Error("OMP transport guard failed during " + phase));
    const child = execFile(
      python,
      [hook, phase, "--protocol", "json"],
      {
        timeout: 30_000,
        maxBuffer: 1_048_576,
        encoding: "utf8",
      },
      (error, stdout) => {
        if (error) return failed();
        try {
          const reply = JSON.parse(stdout);
          if (!reply || typeof reply !== "object" || Array.isArray(reply)) return failed();
          resolve(reply);
        } catch {
          failed();
        }
      },
    );
    child.stdin!.on("error", failed).end(input);
  });
}

/** Match a pending OMP eval to this transport without authorizing the MCP operation. */
export async function beginOmpTransport(tool: string, input: unknown) {
  const python = process.env.HSM_COMPANY_OS_NATIVE_GUARD_PYTHON?.trim();
  const hook = process.env.HSM_COMPANY_OS_NATIVE_GUARD_HOOK?.trim();
  if (!python || !hook) throw new Error("Missing OMP transport guard configuration");
  const call = {
    tool_use_id: "mcp-transport:" + randomUUID(),
    tool_name: "write",
    tool_input: { path: "xd://mcp__" + tool, content: JSON.stringify(input) },
  };
  const pre = await invoke(python, hook, "transport-pre", call);
  if (pre.passthrough === true && !("allowed" in pre)) return;
  if (
    pre.allowed !== true ||
    typeof pre.action_id !== "string" ||
    !pre.action_id ||
    typeof pre.authorization_receipt_id !== "string" ||
    !pre.authorization_receipt_id
  ) {
    throw new Error("OMP transport guard refused the call");
  }
  return async (outcome: "success" | "error", resultDigest: string) => {
    const post = await invoke(python, hook, "post", {
      ...call,
      is_error: outcome === "error",
      tool_response: { result_digest: resultDigest },
    });
    if (
      post.settled !== true ||
      post.action_id !== pre.action_id ||
      post.outcome !== outcome ||
      post.authorization_receipt_id !== pre.authorization_receipt_id ||
      post.tool_name !== tool ||
      post.server_transport !== true ||
      post.nested_transport !== true ||
      typeof post.receipt_event_id !== "string" ||
      !post.receipt_event_id
    ) {
      throw new Error("OMP transport settlement did not match the admitted call");
    }
  };
}
