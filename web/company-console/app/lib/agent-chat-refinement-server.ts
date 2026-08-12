import "server-only";

import { buildChatCompletionRequest, extractChatCompletionText } from "@/app/lib/agent-chat-provider.mjs";
import {
  AGENT_CHAT_REFINEMENT_SYSTEM_PROMPT,
  normalizeRefinementOutput,
} from "@/app/lib/agent-chat-refinement.mjs";
import { readCompanyRuntimeChatBackend, readJsonCapped } from "@/app/lib/agent-chat-server";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";

const MAX_PROVIDER_RESPONSE_BYTES = 128 * 1024;

type RefinementInput = {
  companyId: string;
  message: string;
  persona: string;
  taskTitle: string;
};

export async function refineAgentChatPrompt(input: RefinementInput): Promise<{
  refined: string;
  model: string;
}> {
  const backend = readCompanyRuntimeChatBackend(input.companyId);
  const context = [
    input.persona ? `Destination agent: ${input.persona}` : "",
    input.taskTitle ? `Current task title: ${input.taskTitle}` : "",
  ]
    .filter(Boolean)
    .join("\n");
  const userContent = context ? `${context}\n\nOperator draft:\n${input.message}` : input.message;
  const request = buildChatCompletionRequest({
    backend,
    messages: [
      { role: "system", content: AGENT_CHAT_REFINEMENT_SYSTEM_PROMPT },
      { role: "user", content: userContent },
    ],
    maxTokens: 1_600,
    temperature: 0.1,
    stream: false,
  });

  const response = await companyOsServerFetch(request.url, {
    method: "POST",
    headers: request.headers,
    body: request.body,
  });
  const payload = await readJsonCapped(response, MAX_PROVIDER_RESPONSE_BYTES).catch(async (error) => {
    if (!response.ok) throw new Error(`Intent Refiner model request failed (${response.status})`);
    throw error;
  });
  if (!response.ok) {
    throw new Error(`Intent Refiner model request failed (${response.status})`);
  }

  return {
    refined: normalizeRefinementOutput(extractChatCompletionText(payload)),
    model: backend.model,
  };
}
