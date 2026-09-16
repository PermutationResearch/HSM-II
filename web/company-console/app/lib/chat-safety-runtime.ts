/**
 * Binds the chat safety classifier to the OpenAI-compatible backend a turn
 * runs on. One short, low-temperature, non-streaming completion per direction.
 * Kept separate from chat-safety-policy.ts so the policy stays testable
 * without a model or the server-only fetch wrapper.
 */

import type { AgentChatBackend } from "@/app/lib/agent-chat-server";
import {
  buildChatCompletionRequest,
  extractChatCompletionText,
  isOpenAiCompatibleBackend,
} from "@/app/lib/agent-chat-provider.mjs";
import { extractReplyFromChatCompletionPayload } from "@/app/lib/llm-text-content";
import { asObject } from "@/app/lib/runtime-contract";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import type { SafetyCompletion } from "@/app/lib/chat-safety-policy";

const CLASSIFIER_TIMEOUT_MS = 8_000;
const CLASSIFIER_MAX_TOKENS = 64;

export function safetyCompletionForBackend(backend: AgentChatBackend): SafetyCompletion {
  return async ({ system, user, signal }) => {
    const req = buildChatCompletionRequest({
      backend,
      messages: [
        { role: "system", content: system },
        { role: "user", content: user },
      ],
      maxTokens: CLASSIFIER_MAX_TOKENS,
      temperature: 0,
      stream: false,
    });
    const timeout = AbortSignal.timeout(CLASSIFIER_TIMEOUT_MS);
    const res = await companyOsServerFetch(req.url, {
      method: "POST",
      headers: req.headers,
      body: req.body,
      signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
    });
    if (!res.ok) {
      throw new Error(`safety classifier ${res.status}`);
    }
    const payload = asObject(await res.json().catch(() => null));
    if (!payload) return "";
    const text = isOpenAiCompatibleBackend(backend)
      ? extractChatCompletionText(payload)
      : extractReplyFromChatCompletionPayload(payload);
    return text ?? "";
  };
}
