/** Extract the exact Company approval identity from a runtime tool receipt. */
export function approvalCheckpointFromMessage(message: string, resumeToken?: string | null): {
  approvalKey: string | null;
  resumeToken: string | null;
} {
  const approvalKey = /\bapproval_key=(approval:v1:[0-9a-f]{64})\b/i.exec(message)?.[1]
    ?? /approval required for [`'"](approval:v1:[0-9a-f]{64})[`'"]/i.exec(message)?.[1]
    ?? null;
  const executionId = /\bexecution[_\s-]?id[:=\s]+([0-9a-f-]{36})\b/i.exec(message)?.[1] ?? null;
  return { approvalKey, resumeToken: resumeToken ?? executionId ?? approvalKey };
}
