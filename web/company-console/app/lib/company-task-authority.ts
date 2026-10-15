import { isRecordValue } from "@/app/lib/json-value";

/** Exact execution seams that may use device-authorized tasks-only credentials. */
export function usesCompanyTaskCredential(methodInput: string, path: string[]): boolean {
  const method = methodInput.toUpperCase();
  if (!["POST", "PATCH", "PUT", "DELETE"].includes(method)) return false;
  if (path[0] === "tasks" && path.length === 3) {
    const action = path[2];
    if (method === "PATCH") return action === "context" || action === "sla";
    if (method === "DELETE") return action === "conversation";
    return method === "POST" && [
      "execute-worker", "checkout", "release", "run-telemetry", "stigmergic-note",
      "context-packets", "evidence-packets", "harness-overlay",
      "requires-human", "channel-decision-request",
    ].includes(action);
  }
  if (path[0] !== "companies") return false;
  if (path.length === 3) {
    return method === "POST" && ["tasks", "agent-runs", "agent-chat", "companion-history", "agent-channels"].includes(path[2]);
  }
  if (path.length === 4 && (path[2] === "tasks" || path[2] === "agent-runs")) {
    return method === "PATCH";
  }
  if (path[2] === "tasks" && path.length === 5) {
    return method === "POST" && ["dispatch", "handoffs", "spawn-subagents"].includes(path[4]);
  }
  if (path[2] === "agent-runs" && path.length === 5) {
    return method === "POST" && ["steer", "cancel", "pause", "resume"].includes(path[4]);
  }
  return false;
}

/**
 * The broker establishes the executing actor. A selected persona describes
 * intent/profile, so it must never claim the principal's mutation authority.
 * Keep this to the top-level actor of known JSON task execution requests;
 * approvals, unknown routes, and nested application fields remain unchanged.
 */
export function bindCompanyTaskActor(body: string, method: string, path: string[], principal: string): string {
  if (!principal.trim() || !usesCompanyTaskCredential(method, path)) return body;
  try {
    const parsed: unknown = JSON.parse(body);
    return isRecordValue(parsed) ? JSON.stringify({ ...parsed, actor: principal }) : body;
  } catch {
    return body;
  }
}
