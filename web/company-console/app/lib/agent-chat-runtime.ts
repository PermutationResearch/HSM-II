/**
 * Agent-chat runtime snapshot for operator UI demos (local / small-model visibility).
 */

import { isThinHarnessModel, readAgentChatBackend } from "@/app/lib/agent-chat-server";

/** Parse parameter size in billions from common model id patterns (`qwen2.5:1.5b`, `3b-instruct`, etc.). */
export function parseModelParamBillions(modelId: string): number | null {
  const m = modelId.trim().toLowerCase();
  if (!m) return null;
  const tagged = m.match(/:(\d+(?:\.\d+)?)b\b/);
  if (tagged) return parseFloat(tagged[1]);
  const inline = m.match(/(\d+(?:\.\d+)?)\s*b\b/);
  if (inline) return parseFloat(inline[1]);
  if (/qwen2\.5|qwen2_5/.test(m)) return 1.5;
  return null;
}

export function isSmallLocalModel(modelId: string, maxBillions = 3): boolean {
  const b = parseModelParamBillions(modelId);
  return b !== null && b <= maxBillions;
}

export type AgentChatRuntimeSnapshot = {
  chat: {
    provider: string;
    model: string;
    thinHarness: boolean;
    paramBillions: number | null;
    smallModel: boolean;
  } | null;
  worker: {
    ollama_model: string;
    llm_providers: string[];
    primary_provider: string;
    paramBillions: number | null;
    smallModel: boolean;
  } | null;
  /** One-line label for the chat header strip */
  label: string;
  /** Secondary demo copy */
  demoLine: string;
  smallModelDemo: boolean;
};

function formatProviderLabel(provider: string): string {
  if (provider === "ollama") return "Ollama (local)";
  if (provider === "openrouter") return "OpenRouter";
  return provider;
}

function buildLabel(parts: { worker?: string; chat?: string; model: string; paramB: number | null }): string {
  const size =
    parts.paramB != null && parts.paramB <= 3
      ? `~${parts.paramB}B`
      : parts.paramB != null
        ? `~${parts.paramB}B`
        : null;
  const route = parts.worker ? `Worker · ${parts.worker}` : parts.chat ? `Chat · ${parts.chat}` : "Agent";
  return [route, parts.model, size].filter(Boolean).join(" · ");
}

export async function buildAgentChatRuntimeSnapshot(upstreamBase: string): Promise<AgentChatRuntimeSnapshot> {
  const chatBackend = readAgentChatBackend();
  let workerRaw: Record<string, unknown> | null = null;
  const base = upstreamBase.replace(/\/+$/, "");
  try {
    const res = await fetch(`${base}/api/company/health`, { cache: "no-store" });
    if (res.ok) {
      const j = (await res.json()) as { agent_runtime?: { worker?: Record<string, unknown> } };
      workerRaw = j?.agent_runtime?.worker ?? null;
    }
  } catch {
    workerRaw = null;
  }

  const chat = chatBackend
    ? {
        provider: chatBackend.provider,
        model: chatBackend.model,
        thinHarness: isThinHarnessModel(chatBackend.model),
        paramBillions: parseModelParamBillions(chatBackend.model),
        smallModel: isSmallLocalModel(chatBackend.model),
      }
    : null;

  const workerModel =
    typeof workerRaw?.ollama_model === "string" && workerRaw.ollama_model.trim()
      ? workerRaw.ollama_model.trim()
      : null;
  const workerProviders = Array.isArray(workerRaw?.llm_providers)
    ? workerRaw.llm_providers.filter((p): p is string => typeof p === "string")
    : [];
  const workerPrimary =
    typeof workerRaw?.primary_provider === "string" ? workerRaw.primary_provider : workerProviders[0] ?? "ollama";

  const worker = workerModel
    ? {
        ollama_model: workerModel,
        llm_providers: workerProviders,
        primary_provider: workerPrimary,
        paramBillions: parseModelParamBillions(workerModel),
        smallModel: isSmallLocalModel(workerModel),
      }
    : null;

  const demoModel = worker?.ollama_model ?? chat?.model ?? "unknown";
  const demoParamB = worker?.paramBillions ?? chat?.paramBillions ?? null;
  const smallModelDemo = Boolean(worker?.smallModel || chat?.smallModel);

  const label = buildLabel({
    worker: worker ? formatProviderLabel(worker.primary_provider) : undefined,
    chat: chat && !worker ? formatProviderLabel(chat.provider) : undefined,
    model: demoModel,
    paramB: demoParamB,
  });

  const demoLine = smallModelDemo
    ? "Small local model · full worker loop (tools + memory) — same path as meta-harness smoke"
    : "Worker tools + Company OS memory · meta-harness uses this stream";

  return { chat, worker, label, demoLine, smallModelDemo };
}
