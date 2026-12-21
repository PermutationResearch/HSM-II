/**
 * Agent-chat runtime snapshot for operator UI demos (local / small-model visibility).
 */

import {
  integrationRuntimeLabel,
  resolveConsoleWorkerBackend,
} from "@/app/lib/agent-chat-integrations";
import { isThinHarnessModel } from "@/app/lib/agent-chat-server";
import { isJsonValue, isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

const MAX_RUNTIME_HEALTH_BYTES = 512 * 1024;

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

function parseRuntimeHealthJson(text: string): JsonValue {
  const decoded: unknown = JSON.parse(text);
  if (!isJsonValue(decoded)) throw new Error("runtime response was not valid JSON");
  return decoded;
}

async function readJsonCapped(
  res: Response,
  maxBytes = MAX_RUNTIME_HEALTH_BYTES,
): Promise<JsonValue> {
  const contentLength = res.headers.get("content-length");
  if (contentLength) {
    const parsed = Number.parseInt(contentLength, 10);
    if (Number.isFinite(parsed) && parsed > maxBytes) {
      throw new Error(`runtime response exceeded ${maxBytes} bytes`);
    }
  }
  if (!res.body) {
    const text = await res.text();
    if (new TextEncoder().encode(text).byteLength > maxBytes) {
      throw new Error(`runtime response exceeded ${maxBytes} bytes`);
    }
    return parseRuntimeHealthJson(text);
  }
  const reader = res.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value) continue;
      total += value.byteLength;
      if (total > maxBytes) {
        throw new Error(`runtime response exceeded ${maxBytes} bytes`);
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }
  const body = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    body.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return parseRuntimeHealthJson(new TextDecoder().decode(body));
}

export type AgentChatRuntimeSnapshot = {
  chat: {
    provider: string;
    model: string;
    thinHarness: boolean;
    paramBillions: number | null;
    smallModel: boolean;
    decoding_mode?: string | null;
    console_backend?: string;
  } | null;
  integrations?: {
    rlm_repl: boolean;
    smol_code_harness: boolean;
    codegraph: boolean;
    graphjin: boolean;
    graphify: boolean;
    osiris: boolean;
    opencode_escalation: boolean;
  };
  /** OpenNeko-style stack: GraphJin/graphify intel + selected worker model */
  unifiedStack?: string;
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
  sidecars?: AgentChatSidecarRuntimeSnapshot | null;
  sidecarSummary?: AgentChatSidecarSummary | null;
};

export type AgentChatSidecarRuntimeSnapshot = {
  schema: string;
  cwd?: string;
  generated_at?: string;
  all_required_ready?: boolean;
  dependencies?: Array<{
    source?: string;
    mode?: string;
    installed?: boolean;
    linked?: boolean;
    unavailable_reason?: string | null;
    compatibility_warning?: string | null;
    legacy_bd_alias?: {
      installed?: boolean;
      unavailable_reason?: string | null;
    };
  }>;
  unavailable_reason?: string;
};

export type AgentChatSidecarSummary = {
  summary: string;
  allRequiredReady: boolean;
  readyCount: number;
  blockedCount: number;
  dependencies: Array<{
    source: string;
    label: string;
    status: "ready" | "blocked" | "missing" | "linked";
    detail?: string | null;
  }>;
};

type AgentChatSidecarSummaryDependency = AgentChatSidecarSummary["dependencies"][number];

function formatProviderLabel(provider: string): string {
  if (provider === "ollama") return "Ollama (local)";
  if (provider === "openrouter") return "OpenRouter";
  if (provider === "vllm") return "vLLM (local)";
  if (provider === "sglang") return "SGLang (local)";
  return provider;
}

function buildLabel(parts: {
  worker?: string;
  chat?: string;
  model: string;
  paramB: number | null;
}): string {
  const size =
    parts.paramB != null && parts.paramB <= 3
      ? `~${parts.paramB}B`
      : parts.paramB != null
        ? `~${parts.paramB}B`
        : null;
  const route = parts.worker
    ? `Worker · ${parts.worker}`
    : parts.chat
      ? `Chat · ${parts.chat}`
      : "Agent";
  return [route, parts.model, size].filter(Boolean).join(" · ");
}

export function summarizeSidecarRuntimeSnapshot(
  snapshot: AgentChatSidecarRuntimeSnapshot | null,
): AgentChatSidecarSummary | null {
  const dependencies = snapshot?.dependencies;
  if (!dependencies?.length) return null;

  const normalized: AgentChatSidecarSummaryDependency[] = dependencies.flatMap(
    (dependency): AgentChatSidecarSummaryDependency[] => {
      const source = isStringValue(dependency.source) ? dependency.source : "dependency";
      const blockedDetail =
        isStringValue(dependency.unavailable_reason) && dependency.unavailable_reason.trim()
          ? dependency.unavailable_reason.trim()
          : isStringValue(dependency.compatibility_warning) &&
              dependency.compatibility_warning.trim()
            ? dependency.compatibility_warning.trim()
            : null;
      const installedReady = dependency.installed === true && !dependency.unavailable_reason;

      if (source === "beads_rust") {
        const legacy = dependency.legacy_bd_alias;
        return [
          {
            source: "beads_rust",
            label: "br",
            status: installedReady ? ("ready" as const) : ("blocked" as const),
            detail: blockedDetail,
          },
          {
            source: "beads",
            label: "bd",
            status: legacy?.installed === true ? ("ready" as const) : ("missing" as const),
            detail: legacy?.unavailable_reason ?? null,
          },
        ];
      }
      if (source === "beads_viewer") {
        return [
          {
            source,
            label: "bv",
            status: installedReady ? ("ready" as const) : ("blocked" as const),
            detail: blockedDetail,
          },
        ];
      }
      if (source === "cass_memory_system") {
        return [
          {
            source,
            label: "cm",
            status: installedReady ? ("ready" as const) : ("blocked" as const),
            detail: blockedDetail,
          },
        ];
      }
      if (source === "cass") {
        return [
          {
            source,
            label: "cass",
            status: installedReady ? ("ready" as const) : ("blocked" as const),
            detail: blockedDetail,
          },
        ];
      }
      if (source === "asupersync") {
        return [
          {
            source,
            label: "asupersync",
            status: dependency.linked === true ? ("linked" as const) : ("blocked" as const),
            detail: blockedDetail,
          },
        ];
      }
      return [
        {
          source,
          label: source,
          status: installedReady ? ("ready" as const) : ("blocked" as const),
          detail: blockedDetail,
        },
      ];
    },
  );

  const readyCount = normalized.filter(
    (item) => item.status === "ready" || item.status === "linked",
  ).length;
  const blockedCount = normalized.length - readyCount;
  const summary = normalized.map((item) => `${item.label}:${item.status}`).join(" · ");
  return {
    summary,
    allRequiredReady: snapshot?.all_required_ready === true && blockedCount === 0,
    readyCount,
    blockedCount,
    dependencies: normalized,
  };
}

export async function buildAgentChatRuntimeSnapshot(
  upstreamBase: string,
): Promise<AgentChatRuntimeSnapshot> {
  let workerProviders: string[] = [];
  let workerPrimary = "ollama";
  let workerDefaultModel: string | null = null;
  let workerOllamaModel: string | null = null;
  const base = upstreamBase.replace(/\/+$/, "");
  try {
    const res = await fetch(`${base}/api/company/health`, { cache: "no-store" });
    if (res.ok) {
      const payload = await readJsonCapped(res);
      const agentRuntime =
        isRecordValue(payload) && isRecordValue(payload.agent_runtime)
          ? payload.agent_runtime
          : null;
      const worker = isRecordValue(agentRuntime?.worker) ? agentRuntime.worker : null;
      workerProviders = Array.isArray(worker?.llm_providers)
        ? worker.llm_providers.filter(isStringValue)
        : [];
      workerPrimary = isStringValue(worker?.primary_provider)
        ? worker.primary_provider
        : (workerProviders[0] ?? "ollama");
      workerDefaultModel =
        isStringValue(worker?.default_llm_model) && worker.default_llm_model.trim()
          ? worker.default_llm_model.trim()
          : null;
      workerOllamaModel =
        isStringValue(worker?.ollama_model) && worker.ollama_model.trim()
          ? worker.ollama_model.trim()
          : null;
    }
  } catch {
    workerProviders = [];
    workerPrimary = "ollama";
    workerDefaultModel = null;
    workerOllamaModel = null;
  }

  const workerModel =
    workerPrimary === "ollama" ? workerOllamaModel : (workerDefaultModel ?? workerOllamaModel);
  const chatModel = (workerModel ?? "company-os-runtime").trim() || "company-os-runtime";
  const chat = {
    provider: "company_os" as const,
    model: chatModel,
    thinHarness: isThinHarnessModel(chatModel),
    paramBillions: parseModelParamBillions(chatModel),
    smallModel: isSmallLocalModel(chatModel),
    decoding_mode: null,
  };

  const consoleBackend = resolveConsoleWorkerBackend("repo-intel", "");
  const integrations = {
    rlm_repl: consoleBackend === "rlm_repl",
    smol_code_harness:
      (process.env.HSM_META_HARNESS_EXECUTE ?? "").trim().toLowerCase() === "smol_code",
    codegraph: process.env.HSM_CODEGRAPH_ENABLED !== "0",
    graphjin: process.env.HSM_GRAPHJIN_ENABLED === "1",
    graphify: process.env.HSM_GRAPHIFY_ENABLED !== "0",
    osiris: process.env.HSM_OSIRIS_ENABLED === "1",
    opencode_escalation: process.env.HSM_OPENCODE_ESCALATION === "1",
  };
  const intelLayers = [
    integrations.codegraph ? "codegraph" : null,
    integrations.graphjin ? "graphjin" : null,
    integrations.graphify ? "graphify" : null,
    integrations.osiris ? "osiris" : null,
  ].filter(Boolean);
  const unifiedStack = [
    `${chatModel} · ${integrationRuntimeLabel(consoleBackend)}`,
    intelLayers.length ? `intel: ${intelLayers.join("+")}` : "intel: ledger+tools",
  ]
    .filter(Boolean)
    .join(" · ");

  const worker = workerModel
    ? {
        ollama_model: workerModel,
        llm_providers: workerProviders,
        primary_provider: workerPrimary,
        paramBillions: parseModelParamBillions(workerModel),
        smallModel: isSmallLocalModel(workerModel),
        console_backend: integrationRuntimeLabel(consoleBackend),
      }
    : null;

  const demoModel = worker?.ollama_model ?? chat?.model ?? "unknown";
  const demoParamB = worker?.paramBillions ?? chat?.paramBillions ?? null;
  const smallModelDemo = Boolean(worker?.smallModel || chat?.smallModel);

  const baseLabel = buildLabel({
    worker: worker ? formatProviderLabel(worker.primary_provider) : undefined,
    chat: chat && !worker ? formatProviderLabel(chat.provider) : undefined,
    model: demoModel,
    paramB: demoParamB,
  });
  const label = baseLabel;

  const demoLine = smallModelDemo
    ? `Unified Company OS on ${chatModel} · tools + intel prefixes · meta-harness smoke`
    : `Worker tools + Company OS memory · ${unifiedStack}`;

  // Sidecar proof is owned by Company OS and the worker-visible
  // `company_persona_sidecar_status` tool; Next never spawns a local probe.
  const sidecars = null;
  const sidecarSummary = null;
  return {
    chat,
    worker,
    label,
    demoLine,
    smallModelDemo,
    integrations,
    unifiedStack,
    sidecars,
    sidecarSummary,
  };
}
