const DEFAULT_MODEL = "openrouter/elephant-alpha";
const DEFAULT_OLLAMA_MODEL = "qwen3.5:4b";
const DEFAULT_SGLANG_MODEL = "nvidia/Nemotron-Labs-Diffusion-8B";
const DEFAULT_SGLANG_BASE_URL = "http://127.0.0.1:30000/v1";

export function normalizeModel(m) {
  const t = String(m ?? "").trim();
  if (!t.startsWith("openrouter/")) return t;
  const rest = t.slice("openrouter/".length);
  return rest.includes("/") ? rest : t;
}

function trimBaseUrl(raw, fallback) {
  const value = String(raw ?? "").trim() || fallback;
  return value.replace(/\/+$/, "");
}

export function normalizeOpenAiCompatibleBaseUrl(raw, fallback = DEFAULT_SGLANG_BASE_URL) {
  const base = trimBaseUrl(raw, fallback);
  return base.endsWith("/v1") ? base : `${base}/v1`;
}

function readOpenRouterApiKeyFromEnv(env) {
  const a = typeof env.OPENROUTER_API_KEY === "string" ? env.OPENROUTER_API_KEY.trim() : "";
  const b = typeof env.HSM_OPENROUTER_API_KEY === "string" ? env.HSM_OPENROUTER_API_KEY.trim() : "";
  return a || b || "";
}

export function resolveAgentChatBackendFromEnv(env = process.env) {
  const provider = String(env.HSM_AGENT_CHAT_PROVIDER ?? "").trim().toLowerCase();
  const openRouterKey = readOpenRouterApiKeyFromEnv(env);
  const chatModel = normalizeModel(env.HSM_AGENT_CHAT_MODEL ?? env.DEFAULT_LLM_MODEL ?? DEFAULT_MODEL);

  if (provider === "openrouter") {
    if (!openRouterKey) return null;
    return {
      provider: "openrouter",
      label: "openrouter",
      model: chatModel,
      baseUrl: trimBaseUrl(env.OPENROUTER_API_BASE, "https://openrouter.ai/api/v1"),
      apiKey: openRouterKey,
    };
  }

  if (provider === "sglang" || provider === "nemotron_sglang") {
    return {
      provider: "sglang",
      label: "sglang",
      model: String(env.HSM_AGENT_CHAT_MODEL ?? env.DEFAULT_LLM_MODEL ?? DEFAULT_SGLANG_MODEL).trim() || DEFAULT_SGLANG_MODEL,
      baseUrl: normalizeOpenAiCompatibleBaseUrl(
        env.HSM_SGLANG_BASE_URL ?? env.HSM_NEMOTRON_SGLANG_BASE_URL ?? env.OPENAI_BASE_URL,
      ),
      apiKey: String(env.HSM_SGLANG_API_KEY ?? env.OPENAI_API_KEY ?? "local-sglang").trim() || "local-sglang",
    };
  }

  if (provider === "ollama") {
    return {
      provider: "ollama",
      label: "ollama",
      model: String(env.HSM_AGENT_CHAT_MODEL ?? env.OLLAMA_MODEL ?? DEFAULT_OLLAMA_MODEL).trim() || DEFAULT_OLLAMA_MODEL,
      baseUrl: trimBaseUrl(env.OLLAMA_URL ?? env.OLLAMA_HOST, "http://127.0.0.1:11434"),
    };
  }

  if (openRouterKey) {
    return {
      provider: "openrouter",
      label: "openrouter",
      model: chatModel,
      baseUrl: trimBaseUrl(env.OPENROUTER_API_BASE, "https://openrouter.ai/api/v1"),
      apiKey: openRouterKey,
    };
  }

  return {
    provider: "ollama",
    label: "ollama",
    model: String(env.HSM_AGENT_CHAT_MODEL ?? env.OLLAMA_MODEL ?? DEFAULT_OLLAMA_MODEL).trim() || DEFAULT_OLLAMA_MODEL,
    baseUrl: trimBaseUrl(env.OLLAMA_URL ?? env.OLLAMA_HOST, "http://127.0.0.1:11434"),
  };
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
  const headers = openAiCompat
    ? {
        Authorization: `Bearer ${backend.apiKey ?? "local-sglang"}`,
        "Content-Type": "application/json",
        ...(backend.provider === "openrouter"
          ? {
              "HTTP-Referer": "https://hsm.ai",
              "X-Title": "HSM Company Console",
            }
          : {}),
      }
    : {
        "Content-Type": "application/json",
      };
  const body = openAiCompat
    ? {
        model: backend.model,
        messages,
        max_tokens: maxTokens,
        temperature,
        stream,
      }
    : {
        model: backend.model,
        messages,
        stream,
        options: {
          temperature,
          num_predict: maxTokens,
        },
      };
  return {
    url: chatCompletionsUrl(backend),
    headers,
    body: JSON.stringify(body),
  };
}

export function normalizeChatContent(content) {
  if (typeof content === "string") return content;
  if (Array.isArray(content)) {
    return content
      .map((part) => {
        if (typeof part === "string") return part;
        if (part && typeof part === "object") {
          if (typeof part.text === "string") return part.text;
          if (typeof part.content === "string") return part.content;
        }
        return "";
      })
      .join("");
  }
  return "";
}

export function extractChatCompletionText(payload) {
  const choices = Array.isArray(payload?.choices) ? payload.choices : [];
  const first = choices[0] && typeof choices[0] === "object" ? choices[0] : {};
  const message = first.message && typeof first.message === "object" ? first.message : {};
  const content = normalizeChatContent(message.content).trim();
  if (content) return content;
  return typeof message.reasoning === "string" ? message.reasoning.trim() : "";
}

export function openAiStreamDeltaToText(delta) {
  if (!delta || typeof delta !== "object") return "";
  return normalizeChatContent(delta.content);
}
