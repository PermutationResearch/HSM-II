export const MAX_AGENT_CHAT_STREAM_BUFFER_CHARS = 64 * 1024;
export const MAX_AGENT_CHAT_RESPONSE_CHARS = 512 * 1024;

export class AgentChatStreamBudgetError extends Error {
  readonly code = "agent_chat_stream_budget_exceeded";

  constructor(message: string) {
    super(message);
    this.name = "AgentChatStreamBudgetError";
  }
}

export function appendAgentChatResponseText(current: string, piece: string): string {
  const next = current + piece;
  if (next.length > MAX_AGENT_CHAT_RESPONSE_CHARS) {
    throw new AgentChatStreamBudgetError("AgentChat provider response exceeded the stream text budget");
  }
  return next;
}

export function appendAgentChatStreamBuffer(current: string, chunk: string): string {
  const next = current + chunk;
  if (next.length > MAX_AGENT_CHAT_STREAM_BUFFER_CHARS) {
    throw new AgentChatStreamBudgetError("AgentChat provider stream exceeded the line buffer budget");
  }
  return next;
}
