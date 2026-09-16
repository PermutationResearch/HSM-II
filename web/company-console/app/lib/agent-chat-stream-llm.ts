import {
  buildChatCompletionRequest,
  normalizeChatContent,
  openAiStreamDeltaToText,
} from "@/app/lib/agent-chat-provider.mjs";
import { readTextCapped, type AgentChatBackend } from "@/app/lib/agent-chat-server";
import type { NdjsonLineWriter } from "@/app/lib/agent-chat-stream-runtime";
import {
  appendAgentChatResponseText,
  appendAgentChatStreamBuffer,
} from "@/app/lib/agent-chat-stream-limits";

type ChatMessage = { role: "system" | "user" | "assistant"; content: string };

export async function streamAgentChat(params: {
  backend: AgentChatBackend;
  messages: ChatMessage[];
  maxTokens: number;
  temperature: number;
  write: NdjsonLineWriter;
}): Promise<string> {
  const req = buildChatCompletionRequest({
    backend: params.backend,
    messages: params.messages,
    maxTokens: params.maxTokens,
    temperature: params.temperature,
    stream: true,
  });
  const res = await fetch(req.url, { method: "POST", headers: req.headers, body: req.body });
  if (!res.ok || !res.body) {
    const errText = (await readTextCapped(res, 8_000).catch(() => "")) || res.statusText;
    throw new Error(`LLM ${res.status}: ${errText}`);
  }

  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  let full = "";
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      buffer = appendAgentChatStreamBuffer(buffer, decoder.decode(value, { stream: true }));
      const lines = buffer.split(/\n/);
      buffer = lines.pop() ?? "";
      for (const raw of lines) {
        const line = raw.trim();
        if (!line || line === "data: [DONE]") continue;
        const payload = line.startsWith("data:") ? line.slice(5).trim() : line;
        let json;
        try {
          json = JSON.parse(payload);
        } catch {
          // Ignore partial/non-JSON stream keepalive lines.
          continue;
        }
        const piece =
          params.backend.provider === "ollama"
            ? normalizeChatContent(json?.message?.content)
            : openAiStreamDeltaToText(json?.choices?.[0]?.delta);
        if (piece) {
          full = appendAgentChatResponseText(full, piece);
          await params.write({ type: "stream_event", event: "text_delta", text: piece });
        }
      }
    }
  } finally {
    await reader.cancel().catch(() => {});
    reader.releaseLock();
  }
  return full.trim();
}
