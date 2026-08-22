import { isRecordValue, isStringValue } from "./runtime-value-predicates.mjs";

const DEFAULT_SGLANG_BASE_URL = "http://127.0.0.1:30000/v1";

/**
 * Transport-neutral request/response helpers for the Company OS runtime.
 * Canonical routes receive their backend from `readCompanyRuntimeChatBackend`
 * and this module must not inspect runtime environment variables or resolve
 * provider credentials.
 * Local-provider objects may still be used by isolated compatibility tests.
 */

function trimBaseUrl(raw, fallback) {
  const value = String(raw ?? "").trim() || fallback;
  return value.replace(/\/+$/, "");
}

export function normalizeOpenAiCompatibleBaseUrl(raw, fallback = DEFAULT_SGLANG_BASE_URL) {
  const base = trimBaseUrl(raw, fallback);
  return base.endsWith("/v1") ? base : `${base}/v1`;
}

export function isOpenAiCompatibleBackend(backend) {
  return (
    backend?.provider === "openrouter" ||
    backend?.provider === "sglang" ||
    backend?.provider === "company_os"
  );
}

export function chatCompletionsUrl(backend) {
  if (isOpenAiCompatibleBackend(backend)) {
    return `${trimBaseUrl(backend.baseUrl, DEFAULT_SGLANG_BASE_URL)}/chat/completions`;
  }
  return `${trimBaseUrl(backend.baseUrl, "http://127.0.0.1:11434")}/api/chat`;
}

export function buildChatCompletionRequest(params) {
  const { backend, messages, maxTokens, temperature, stream } = params;
  const openAiCompat = isOpenAiCompatibleBackend(backend);
  /** @type {Record<string, string>} */
  const headers = { "Content-Type": "application/json" };
  if (openAiCompat) {
    headers.Authorization = `Bearer ${backend.apiKey ?? "local-sglang"}`;
  }
  if (openAiCompat && backend.provider === "openrouter") {
    headers["HTTP-Referer"] = "https://hsm.ai";
    headers["X-Title"] = "HSM Company Console";
  }
  const body = openAiCompat
    ? {
        model: backend.model,
        messages,
        max_tokens: maxTokens,
        temperature,
        stream,
        ...(backend.hostModelBinding ? { host_model_binding: backend.hostModelBinding } : {}),
      }
    : {
        model: backend.model,
        messages,
        stream,
        options: {
          temperature,
          num_predict: maxTokens,
        },
        ...(backend.hostModelBinding ? { host_model_binding: backend.hostModelBinding } : {}),
      };
  return {
    url: chatCompletionsUrl(backend),
    headers,
    body: JSON.stringify(body),
  };
}

export function normalizeChatContent(content) {
  if (isStringValue(content)) return content;
  if (Array.isArray(content)) {
    return content
      .map((part) => {
        if (isStringValue(part)) return part;
        if (isRecordValue(part)) {
          if (isStringValue(part.text)) return part.text;
          if (isStringValue(part.content)) return part.content;
        }
        return "";
      })
      .join("");
  }
  return "";
}

export function extractChatCompletionText(payload) {
  const choices = Array.isArray(payload?.choices) ? payload.choices : [];
  const first = isRecordValue(choices[0]) ? choices[0] : {};
  const message = isRecordValue(first.message) ? first.message : {};
  const content = normalizeChatContent(message.content).trim();
  if (content) return content;
  return isStringValue(message.reasoning) ? message.reasoning.trim() : "";
}

export function openAiStreamDeltaToText(delta) {
  if (!isRecordValue(delta)) return "";
  return normalizeChatContent(delta.content);
}
