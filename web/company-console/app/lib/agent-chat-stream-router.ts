import { looksLikeOperatorMetaQuestion } from "@/app/lib/agent-chat-server";

function looksLikeModelCapabilityDenial(text: string): boolean {
  const low = text.toLowerCase();
  return (
    /\b(don'?t|do not) have the capability\b/.test(low) ||
    (/\b(write|edit|modify|run)\b.*\b(code|commands?)\b/.test(low) &&
      /\b(cannot|can't|unable|don'?t)\b/.test(low)) ||
    /\b(as an ai language model|as a language model)\b/.test(low)
  );
}

export function repairOperatorMetaReply(operatorText: string, reply: string): string {
  if (!looksLikeOperatorMetaQuestion(operatorText)) return reply;
  if (!looksLikeModelCapabilityDenial(reply)) return reply;
  return "Yes — in Company OS I run through the leased worker with tools, memory, tasks, skills, and MCP/connector routes. Tell me what outcome you want and I can route it.";
}
