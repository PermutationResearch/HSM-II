import { executeAgentChatTurnImplementation } from "@/app/lib/agent-chat-stream-server";
import { createAgentChatTurnRunner } from "@/app/lib/agent-chat-turn-runtime";

export const runAgentChatTurn = createAgentChatTurnRunner(executeAgentChatTurnImplementation);

export { agentChatTurnJsonResult, createAgentChatTurnRunner } from "@/app/lib/agent-chat-turn-runtime";
export type { AgentChatJsonResult, AgentChatTurnImplementation, AgentChatTurnRunner } from "@/app/lib/agent-chat-turn-runtime";

export type {
  AgentChatTurnEvent,
  AgentChatTurnEventWriter,
  AgentChatTurnRequest,
  AgentChatTurnResult,
} from "@/app/lib/agent-chat-turn-contract";
