import test from "node:test";
import assert from "node:assert/strict";

import {
  buildChatCompletionRequest,
  chatCompletionsUrl,
  extractChatCompletionText,
  isOpenAiCompatibleBackend,
  normalizeOpenAiCompatibleBaseUrl,
  resolveAgentChatBackendFromEnv,
} from "../app/lib/agent-chat-provider.mjs";

test("resolves sglang as a local OpenAI-compatible backend", () => {
  const backend = resolveAgentChatBackendFromEnv({
    HSM_AGENT_CHAT_PROVIDER: "sglang",
    HSM_SGLANG_BASE_URL: "http://127.0.0.1:30000",
  });

  assert.deepEqual(backend, {
    provider: "sglang",
    label: "sglang",
    model: "nvidia/Nemotron-Labs-Diffusion-8B",
    baseUrl: "http://127.0.0.1:30000/v1",
    apiKey: "local-sglang",
  });
  assert.equal(isOpenAiCompatibleBackend(backend), true);
  assert.equal(chatCompletionsUrl(backend), "http://127.0.0.1:30000/v1/chat/completions");
});

test("builds OpenAI-compatible request shape for sglang", () => {
  const backend = resolveAgentChatBackendFromEnv({
    HSM_AGENT_CHAT_PROVIDER: "nemotron_sglang",
    HSM_SGLANG_BASE_URL: "http://localhost:30000/v1/",
    HSM_AGENT_CHAT_MODEL: "nvidia/Nemotron-Labs-Diffusion-14B",
  });

  const req = buildChatCompletionRequest({
    backend,
    messages: [{ role: "user", content: "Say OK" }],
    maxTokens: 64,
    temperature: 0.2,
    stream: true,
  });

  assert.equal(req.url, "http://localhost:30000/v1/chat/completions");
  assert.equal(req.headers.Authorization, "Bearer local-sglang");
  assert.deepEqual(JSON.parse(req.body), {
    model: "nvidia/Nemotron-Labs-Diffusion-14B",
    messages: [{ role: "user", content: "Say OK" }],
    max_tokens: 64,
    temperature: 0.2,
    stream: true,
  });
});

test("builds authenticated API-client shape for Company OS runtime", () => {
  const backend = {
    provider: "company_os",
    label: "company_os_runtime",
    model: "openai/gpt-4o-mini",
    baseUrl: "http://127.0.0.1:3847/api/company/companies/company-1/runtime/v1",
    apiKey: "company-os-runtime",
  };
  assert.equal(isOpenAiCompatibleBackend(backend), true);
  const req = buildChatCompletionRequest({
    backend,
    messages: [{ role: "user", content: "hello" }],
    maxTokens: 64,
    temperature: 0.2,
    stream: true,
  });
  assert.equal(
    req.url,
    "http://127.0.0.1:3847/api/company/companies/company-1/runtime/v1/chat/completions",
  );
  assert.equal(req.headers.Authorization, "Bearer company-os-runtime");
  assert.equal(req.headers["HTTP-Referer"], undefined);
});

test("normalizes OpenAI-compatible base urls", () => {
  assert.equal(
    normalizeOpenAiCompatibleBaseUrl("http://127.0.0.1:30000/"),
    "http://127.0.0.1:30000/v1",
  );
  assert.equal(
    normalizeOpenAiCompatibleBaseUrl("http://127.0.0.1:30000/v1/"),
    "http://127.0.0.1:30000/v1",
  );
});

test("extracts text from OpenAI-compatible chat completion payloads", () => {
  const text = extractChatCompletionText({
    choices: [{ message: { content: [{ type: "text", text: "hello" }] } }],
  });
  assert.equal(text, "hello");
});
